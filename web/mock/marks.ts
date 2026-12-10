// The mock's marks: a reply of photos to mark, and marked sends checked as
// the server checks them (crates/chat-router/src/marks.rs), echoed with
// `marks`, `marked`, and `spoken`, accepted, or rejected, and their
// transcripts sent by `edit`.
import { readFileSync } from "node:fs";
type J = any;

/** Thirty seconds at 30 fps, each frame showing its number: exact frames can be told apart. */
const COUNT = readFileSync(new URL("../../ios/App/Tests/Media/count.mp4", import.meta.url));

export interface MarkDeps {
  add(message: J): J;
  emit(frame: J): void;
  out(ws: any, text: string): void;
  later(fn: () => void, ms: number): void;
  blobs: Record<string, J>;
  messages: J[];
  features: J;
  failures: Record<string, { message: string }>;
  svg(hue: number, label: string, w?: number, h?: number): string;
  /** Keeps bytes as a copy `media` grants and `/media/` streams, named by their hash. */
  keep(bytes: Buffer, mime: string, file_name: string, extra?: J, attachment?: boolean): J;
  tone(seconds: number, freq?: number): string;
}

const MAX_MARKS = 20;
const MAX_NOTE = 1000;
const EPSILON = 1e-6;

/** A marked send as the mock took it, for tests to read back. */
interface Taken {
  client_id: string;
  text?: string;
  reply_to?: string;
  marks: J[];
  attachments: { kind: string; mime: string; marks?: number[]; data: string; duration?: number }[];
}

function isControl(ch: string) {
  const code = ch.codePointAt(0)!;
  return ch !== "\n" && (code <= 0x1f || (code >= 0x7f && code <= 0x9f));
}

export function createMarks(deps: MarkDeps) {
  const taken: Taken[] = [];
  /** What each spoken clip says, in order, as the next sends' transcripts. */
  let heard: string[] = [];
  /** The last marked send's message, which `/drop-marked` says the agent dropped. */
  let lastOwner: J | undefined;

  /** The media this chat showed, live or in a history copy: `m-` blobs only. */
  function shown(topic: string | null): Map<string, J> {
    const media = new Map<string, J>();
    for (const m of deps.messages) {
      if ((m.topic ?? null) !== topic) continue;
      for (const b of m.blobs ?? []) if (typeof b.id === "string" && b.id.startsWith("m-")) media.set(b.id, b);
    }
    return media;
  }

  /** Why Vendetta refuses these marks, else undefined: the server's rules. */
  function problem(frame: J, media: Map<string, J>): string | undefined {
    const marks: J[] = frame.marks;
    if (!Array.isArray(marks) || marks.length < 1 || marks.length > MAX_MARKS) return `Send 1 to ${MAX_MARKS} marks`;
    for (const [index, mark] of marks.entries()) {
      if (mark.number !== index + 1) return "Marks are numbered 1 to N in order";
      const note: string = mark.note ?? "";
      if ([...note].length > MAX_NOTE) return `A mark's note is at most ${MAX_NOTE} characters`;
      if ([...note].some(isControl)) return "A mark's note has a control character";
      const item = media.get(mark.blob);
      if (!item) return "A mark names media that message does not have";
      if (mark.track !== undefined || mark.cue !== undefined) continue;
      if (mark.rect && mark.stroke) return "A mark has one place";
      if (mark.rect) {
        const r = mark.rect;
        const ok = [r.x, r.y, r.w, r.h].every(Number.isFinite) && r.x >= 0 && r.y >= 0 && r.w > 0 && r.h > 0 && r.x + r.w <= 1 + EPSILON && r.y + r.h <= 1 + EPSILON;
        if (!ok) return "A mark's rectangle must lie within the picture";
      }
      if (mark.stroke) {
        const s = mark.stroke;
        if (!(s.points?.length >= 2 && s.points.length <= 64)) return "A highlight has 2 to 64 points";
        if (!(Number.isFinite(s.width) && s.width > 0 && s.width <= 0.25)) return "A highlight's width is above 0 and at most 0.25";
        if (!s.points.flat().every((v: number) => Number.isFinite(v) && v >= 0 && v <= 1)) return "A highlight must lie within the picture";
      }
      const audio = item.mime.startsWith("audio/");
      if (audio && (mark.rect || mark.stroke)) return "An audio mark is a time or a segment";
      if (audio || item.mime.startsWith("video/")) {
        const duration = item.duration_ms ?? 0;
        if (mark.at_ms !== undefined && mark.start_ms === undefined && mark.end_ms === undefined) {
          if (mark.at_ms > duration) return "A mark's frame is past the video's end";
        } else if (mark.at_ms === undefined && mark.start_ms !== undefined && mark.end_ms !== undefined) {
          if (!(mark.start_ms < mark.end_ms && mark.end_ms <= duration)) return "A mark's segment must start before it ends, within the video";
        } else return "A mark on a video or audio file names a time or a segment";
      } else {
        if (mark.at_ms !== undefined || mark.start_ms !== undefined || mark.end_ms !== undefined) return "A mark on a photo has no time";
        if (!mark.rect && !mark.stroke) return "A mark on a photo has a rectangle or a highlight";
      }
    }
    const atts: J[] = frame.attachments ?? [];
    const pictures = atts.filter((a) => a.kind === "photo");
    const clips = atts.filter((a) => a.kind === "voice");
    if (pictures.length > 10) return "At most 10 marked pictures";
    let total = 0;
    const counts = marks.map(() => 0);
    for (const picture of pictures) {
      if (!["image/jpeg", "image/png"].includes(picture.mime)) return "A marked picture is a JPEG or PNG";
      const bytes = Math.floor((picture.data.length * 3) / 4);
      if (bytes > 8 * 1024 * 1024) return "A marked picture is at most 8 MiB";
      total += bytes;
      if (!picture.marks?.length) return "A marked picture names its marks";
      let frameKey: string | undefined;
      for (const n of picture.marks) {
        const mark = marks[n - 1];
        if (!mark || n < 1) return "A marked picture names a mark that is not there";
        if (mark.track !== undefined) return "A cue mark has no picture";
        if (media.get(mark.blob)?.mime.startsWith("audio/")) return "An audio mark has no picture";
        counts[n - 1]++;
        const at = `${mark.blob}@${mark.at_ms ?? mark.start_ms}`;
        frameKey ??= at;
        if (frameKey !== at) return "A marked picture shows one photo or one video frame";
      }
    }
    if (total > 16 * 1024 * 1024) return "Marked pictures are at most 16 MiB in all";
    for (const [i, mark] of marks.entries()) {
      const placed = !!(mark.rect || mark.stroke);
      if (counts[i] > 1 || (placed && counts[i] !== 1)) return "Each mark with a place is on exactly one picture";
    }
    if (clips.length) {
      if (!deps.features.transcription) return "Voice marks need [transcription] in the Vendetta config";
      const spokenMarks = clips.flatMap((c) => c.marks ?? []);
      if (new Set(spokenMarks).size !== spokenMarks.length) return "At most one recording per mark";
      if (clips.filter((c) => !c.marks?.length).length > 1) return "At most one spoken reply";
      if (clips.some((c) => !c.marks?.length) && frame.text) return "A spoken reply has no text";
      const seconds = clips.reduce((sum, c) => sum + (c.duration ?? 0), 0);
      if (seconds > deps.features.voice_max_seconds + 5) return "The recordings are longer than one send takes";
      const bytes = clips.reduce((sum, c) => sum + Math.floor((c.data.length * 3) / 4), 0);
      if (bytes > 16 * 1024 * 1024) return "The recordings are larger than one send takes";
    }
    return undefined;
  }

  /** A send with `marks`: checked whole, then echoed as the owner's message. Returns whether it was one. */
  function send(ws: any, frame: J): boolean {
    if (!Array.isArray(frame.marks)) return false;
    const topic = frame.topic ?? null;
    const media = shown(topic);
    const refused = deps.failures.marks?.message ?? problem(frame, media);
    if (refused) {
      deps.out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: refused }));
      return true;
    }
    lastOwner = undefined;
    taken.push({ client_id: frame.client_id, text: frame.text, reply_to: frame.reply_to, marks: frame.marks, attachments: frame.attachments ?? [] });
    const marked: J[] = [];
    for (const mark of frame.marks) if (!marked.some((b) => b.id === mark.blob)) marked.push(media.get(mark.blob));
    const clips: J[] = (frame.attachments ?? []).filter((a: J) => a.kind === "voice");
    const spoken = clips.map((clip, index) => {
      const id = `b${frame.client_id.slice(0, 8)}v${index}`;
      deps.blobs[id] = { mime: clip.mime, data: clip.data, duration: clip.duration };
      const size = Math.floor((clip.data.length * 3) / 4);
      return { ...(clip.marks?.length ? { mark: clip.marks[0] } : {}), blob: { id, mime: clip.mime, size, ...(clip.duration !== undefined ? { duration: clip.duration } : {}) } };
    });
    const owner = deps.add({
      topic,
      from: "owner",
      ts: Date.now(),
      kind: "text",
      text: frame.text ?? "",
      format: "plain",
      client_id: frame.client_id,
      reply_to: frame.reply_to,
      marks: frame.marks,
      marked,
      ...(spoken.length ? { spoken } : {}),
    });
    lastOwner = owner;
    deps.out(ws, JSON.stringify({ type: "sent", client_id: frame.client_id, id: owner.id }));
    deps.emit({ type: "message", message: owner });
    deps.later(() => deps.emit({ type: "delivered", id: owner.id }), 200);
    // `/fail?request=marks.transcribe` fails a spoken send's transcription: Vendetta rejects it whole.
    if (spoken.length && deps.failures["marks.transcribe"]) {
      deps.later(() => deps.emit({ type: "outcome", topic, id: owner.id, outcome: "rejected" }), 700);
      return true;
    }
    if (spoken.length) {
      deps.later(() => {
        owner.spoken = spoken.map((s, i) => ({ ...s, transcript: heard[i] ?? (s.mark !== undefined ? `Spoken note for mark ${s.mark}` : "The reply, spoken") }));
        heard = heard.slice(spoken.length);
        owner.outcome = "accepted";
        owner.edited = Date.now();
        deps.emit({ type: "edit", message: owner });
        deps.emit({ type: "outcome", topic, id: owner.id, outcome: "accepted" });
      }, 900);
    } else deps.later(() => deps.emit({ type: "outcome", topic, id: owner.id, outcome: "accepted" }), 400);
    return true;
  }

  /** A reply with photos, live: its text, then each photo as a message of its own. */
  function photoReply(topic: string, count: number) {
    const live = [deps.add({ topic, from: "agent", ts: Date.now(), text: "Two takes on the checkout header.", format: "markdown" })];
    for (let i = 0; i < count; i++) {
      const id = "m-" + String(i + 6).repeat(32).slice(0, 32);
      const [w, h] = i % 2 ? [800, 1200] : [1600, 900];
      deps.blobs[id] = { mime: "image/svg+xml", data: deps.svg(200 + i * 60, `Take ${i + 1}`, w, h), file_name: `take-${i + 1}.svg` };
      live.push(deps.add({ topic, from: "agent", ts: Date.now(), kind: "image", text: "", format: "plain", blob: { id, mime: "image/svg+xml", size: 4096, width: w, height: h, file_name: `take-${i + 1}.svg` } }));
    }
    for (const message of live) deps.emit({ type: "message", message });
    return live;
  }

  const kept = (mime: string, bytes: Buffer, file_name: string, extra: J) => deps.keep(bytes, mime, file_name, extra);

  /** A reply with a video and an audio file, live. */
  function videoReply(topic: string) {
    const video = kept("video/mp4", COUNT, "count.mp4", { width: 256, height: 144, duration_ms: 30_000, frame_rate: 30 });
    const sound = kept("audio/wav", Buffer.from(deps.tone(2.4, 520), "base64"), "whoosh-2.wav", { duration_ms: 2400 });
    const live = [
      deps.add({ topic, from: "agent", ts: Date.now(), text: "The countdown and its whoosh: [count](/w/count.mp4) [whoosh](/w/whoosh-2.wav)", format: "markdown" }),
      deps.add({ topic, from: "agent", ts: Date.now(), kind: "video", text: "", format: "plain", blob: video }),
      deps.add({ topic, from: "agent", ts: Date.now(), kind: "audio", text: "whoosh", format: "plain", blob: sound }),
    ];
    for (const message of live) deps.emit({ type: "message", message });
    return live;
  }

  /** A reply that links a PDF, live: its text, then the file as a document of its own. */
  function fileReply(topic: string) {
    const pdf = deps.keep(Buffer.from("%PDF-1.7\n% Intro meeting plan\n"), "application/pdf", "Intro-Meeting-Plan.pdf", {}, true);
    const live = [
      deps.add({ topic, from: "agent", ts: Date.now(), text: "The plan: [Meeting plan](/w/Intro-Meeting-Plan.pdf)", format: "markdown" }),
      deps.add({ topic, from: "agent", ts: Date.now(), kind: "document", text: "Meeting plan", format: "plain", blob: pdf }),
    ];
    for (const message of live) deps.emit({ type: "message", message });
    return live;
  }

  function route(url: URL): Response | undefined {
    if (url.pathname === "/file-reply") return Response.json(fileReply(url.searchParams.get("topic") ?? "t4").map((m) => m.id));
    if (url.pathname === "/video-reply") return Response.json(videoReply(url.searchParams.get("topic") ?? "t4").map((m) => m.id));
    if (url.pathname === "/photo-reply") {
      const live = photoReply(url.searchParams.get("topic") ?? "t4", Number(url.searchParams.get("n") ?? 2));
      return Response.json(live.map((m) => m.id));
    }
    if (url.pathname === "/marked-sends") return Response.json(taken.map((t) => ({ ...t, attachments: t.attachments.map(({ data, ...a }) => ({ ...a, bytes: Math.floor((data.length * 3) / 4) })) })));
    if (url.pathname === "/marked-picture") {
      // One picture a marked send carried, as sent: `send` and `index` count from 0.
      const send = taken[Number(url.searchParams.get("send") ?? 0)];
      const picture = send?.attachments.filter((a) => a.kind === "photo")[Number(url.searchParams.get("index") ?? 0)];
      if (!picture) return new Response("none", { status: 404 });
      return new Response(Buffer.from(picture.data, "base64"), { headers: { "Content-Type": picture.mime } });
    }
    if (url.pathname === "/drop-marked") {
      // The agent dropped the last marked prompt Vendetta accepted, as Claude does after Escape.
      if (!lastOwner) return new Response("none", { status: 404 });
      lastOwner.outcome = "accepted";
      lastOwner.receipt = "dropped";
      deps.emit({ type: "edit", message: lastOwner });
      return new Response(lastOwner.id);
    }
    if (url.pathname === "/heard") {
      // What the next spoken clips say, in order.
      heard = url.searchParams.getAll("text");
      return new Response("set");
    }
    return undefined;
  }

  function reset() {
    taken.length = 0;
    lastOwner = undefined;
    heard = [];
  }

  return { send, route, reset };
}
