import { describe, expect, it } from "vitest";
import { apply, emptyState } from "./chatState";
import {
  type DraftMark,
  type MarkDraft,
  type MarkRegion,
  VideoFrames,
  addMark,
  draftProblem,
  fitted,
  fromWireMark,
  hasControl,
  markDuration,
  markGroups,
  markPictures,
  markTime,
  mediaItems,
  newDraft,
  noteLength,
  numberedDraft,
  removeMark,
  sendVoices,
  sentText,
  setCue,
  simplified,
  strokeBounds,
  strokeValid,
  updateMark,
  voiceProblem,
  wireMark,
} from "./marks";
import type { Blob, Message } from "./models";
import mediaFixture from "../../../fixtures/app/media.json";
import historyFixture from "../../../fixtures/app/media-history.json";
import voiceFixture from "../../../fixtures/app/media-voice.json";

const video: Blob = { id: "m-video", mime: "video/mp4", size: 100, width: 1920, height: 1080, durationMs: 12_480 };
const photo: Blob = { id: "m-photo", mime: "image/png", size: 100, width: 1600, height: 900 };
const sound: Blob = { id: "m-sound", mime: "audio/wav", size: 100, durationMs: 1850 };
const rect: MarkRegion = { rect: { x: 0.1, y: 0.2, w: 0.3, h: 0.3 } };

const draft = () => newDraft("1", "42", [video.id, photo.id]);

function add(d: MarkDraft, mark: Partial<DraftMark> & { blob: string }): MarkDraft {
  return addMark(d, { note: "", ...mark })[0];
}

describe("numbering", () => {
  it("goes by media, then time, then creation", () => {
    let d = draft();
    d = add(d, { blob: photo.id, note: "label", region: rect });
    d = add(d, { blob: video.id, note: "slower", time: { start: 5000, end: 7500 } });
    d = add(d, { blob: video.id, note: "logo", time: { at: 3200 }, region: rect });
    d = add(d, { blob: photo.id, note: "axis", region: rect });
    expect(d.marks.map((m) => m.note)).toEqual(["logo", "slower", "label", "axis"]);
    expect(d.marks.map((m) => m.number)).toEqual([1, 2, 3, 4]);
    d = removeMark(d, d.marks[0].id);
    expect(d.marks.map((m) => m.note)).toEqual(["slower", "label", "axis"]);
    expect(d.marks.map((m) => m.number)).toEqual([1, 2, 3]);
    d = updateMark(d, { ...d.marks[0], time: { start: 100, end: 200 } });
    expect(d.marks[0].note).toBe("slower");
  });

  it("puts a video's cue marks after its frame marks, in the order made", () => {
    let d = draft();
    d = add(d, { blob: video.id, note: "cue", time: { start: 0, end: 900 }, cue: { track: "m-t", cue: 1 } });
    d = add(d, { blob: video.id, note: "late", time: { at: 9000 } });
    d = add(d, { blob: video.id, note: "cue2", time: { start: 0, end: 500 }, cue: { track: "m-t", cue: 2, edit: "remove" } });
    d = add(d, { blob: photo.id, note: "p", region: rect });
    expect(d.marks.map((m) => m.note)).toEqual(["late", "cue", "cue2", "p"]);
  });

  it("keeps one mark per cue, and a spoken note through an edit", () => {
    let d = draft();
    const voice = { id: "local-voice-1", mime: "audio/webm", size: 10, duration: 2 };
    [d] = setCue(d, { blob: video.id, note: "", time: { start: 0, end: 900 }, cue: { track: "m-t", cue: 1 }, voice });
    [d] = setCue(d, { blob: video.id, note: "now", time: { start: 0, end: 900 }, cue: { track: "m-t", cue: 1, edit: "change", suggest: "x" } });
    expect(d.marks).toHaveLength(1);
    expect(d.marks[0].voice).toEqual(voice);
    [d] = setCue(d, { blob: video.id, note: "", time: { at: 100 }, cue: { track: "m-t", cue: 1, edit: "add", suggest: "y" } });
    expect(d.marks).toHaveLength(2);
    [d] = setCue(d, undefined, d.marks[0].id);
    expect(d.marks).toHaveLength(1);
  });
});

describe("pictures", () => {
  it("group marks by photo and frame", () => {
    let d = draft();
    d = add(d, { blob: video.id, note: "a", time: { at: 3200 }, region: rect });
    d = add(d, { blob: video.id, note: "b", time: { start: 3200, end: 4000 } });
    d = add(d, { blob: video.id, note: "c", time: { start: 8000, end: 9000 } });
    d = add(d, { blob: video.id, note: "d", time: { at: 10_000 } });
    d = add(d, { blob: photo.id, note: "e", region: rect });
    d = add(d, { blob: photo.id, note: "f", region: { stroke: { width: 0.02, points: [[0.1, 0.1], [0.2, 0.2]] } } });
    expect(markPictures(d)).toEqual([
      { blob: video.id, timeMs: 3200, numbers: [1, 2] },
      { blob: video.id, timeMs: 10_000, numbers: [4] },
      { blob: photo.id, numbers: [5, 6] },
    ]);
    expect(draftProblem(d, [video, photo])).toBeUndefined();
  });

  it("drop frame-only pictures first when too many", () => {
    let d = draft();
    for (let i = 0; i < 9; i++) d = add(d, { blob: video.id, time: { at: i * 1000 }, region: rect });
    d = add(d, { blob: video.id, time: { at: 11_000 } });
    d = add(d, { blob: photo.id, region: rect });
    expect(markPictures(d)).toHaveLength(10);
    expect(markPictures(d).some((p) => p.timeMs === 11_000)).toBe(false);
    expect(draftProblem(d, [video, photo])).toBeUndefined();
    d = add(d, { blob: video.id, time: { at: 12_000 }, region: rect });
    expect(draftProblem(d, [video, photo])).toBe("At most 10 marked pictures: mark fewer frames.");
  });

  it("never go for sounds or cues", () => {
    let d = { ...newDraft("1", "t", [video.id, sound.id]), audio: [sound.id] };
    d = add(d, { blob: sound.id, time: { at: 420 } });
    d = add(d, { blob: video.id, time: { start: 0, end: 500 }, cue: { track: "m-t", cue: 1 }, note: "x" });
    expect(markPictures(d)).toEqual([]);
  });
});

describe("checks mirror Muxscope's", () => {
  it("say what is wrong", () => {
    let d = draft();
    expect(draftProblem(d, [video, photo])).toBe("Add a mark first.");
    d = add(draft(), { blob: photo.id, time: { at: 10 }, region: rect });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1 can't have a time on a photo.");
    d = add(draft(), { blob: photo.id });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1 needs a place on the photo.");
    d = add(draft(), { blob: video.id, region: rect });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1 needs a time.");
    d = add(draft(), { blob: video.id, time: { at: 20_000 } });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1 is past the video's end.");
    d = add(draft(), { blob: video.id, time: { start: 500, end: 500 } });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1's segment must end after it starts.");
    d = add(draft(), { blob: video.id, note: "x".repeat(1001), time: { at: 1 } });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1's note is longer than 1000 characters.");
    d = add(draft(), { blob: video.id, note: "line\nnext", time: { at: 1 } });
    expect(draftProblem(d, [video, photo])).toBeUndefined();
    d = add(d, { blob: video.id, note: "tab\there", time: { at: 2 } });
    expect(draftProblem(d, [video, photo])).toBe("Mark 2's note has a control character.");
    d = add(draft(), { blob: photo.id, region: { rect: { x: 0.8, y: 0, w: 0.3, h: 0.1 } } });
    expect(draftProblem(d, [video, photo])).toBe("Mark 1 is outside the picture.");
    d = add(draft(), { blob: photo.id, region: rect });
    expect(draftProblem(d, [video])).toBe("Mark 1 is on media that is gone.");
    const audio = { ...newDraft("1", "t", [sound.id]), audio: [sound.id] };
    expect(draftProblem(add(audio, { blob: sound.id, time: { at: 1 }, region: rect }), [sound])).toBe("Mark 1: an audio mark is a time or a segment.");
    expect(draftProblem(add(audio, { blob: sound.id, time: { start: 900, end: 1600 } }), [sound])).toBeUndefined();
    let many = draft();
    for (let i = 0; i < 21; i++) many = add(many, { blob: photo.id, region: rect });
    expect(draftProblem(many, [video, photo])).toBe("At most 20 marks.");
  });

  it("count notes by scalars, refusing only Cc but newline", () => {
    const family = "👨‍👩‍👧";
    expect(noteLength(family)).toBe(5);
    expect(hasControl(family)).toBe(false);
    expect(hasControl("zero​width and soft­hyphen")).toBe(false);
    expect(hasControl("two\nlines")).toBe(false);
    expect(hasControl("tab\there")).toBe(true);
    expect(hasControl("bell\u0007")).toBe(true);
    expect(hasControl("c1\u0085")).toBe(true);
    const long = "a".repeat(999) + family;
    expect(noteLength(long)).toBeGreaterThan(1000);
    expect(noteLength(fitted(long))).toBe(1000);
  });

  it("asks the cue checks about cue marks", () => {
    let d = add(draft(), { blob: video.id, note: "", time: { start: 0, end: 900 }, cue: { track: "m-t", cue: 1 } });
    const checks = { mark: () => "Cue 1 is gone.", all: () => undefined };
    expect(draftProblem(d, [video, photo], checks)).toBe("Cue 1 is gone.");
    d = add(d, { blob: video.id, time: { at: 1 } });
    expect(draftProblem(d, [video, photo], { mark: () => undefined, all: () => "Too long." })).toBe("Too long.");
  });
});

describe("strokes", () => {
  it("simplify to the bound", () => {
    const points = Array.from({ length: 500 }, (_, i) => {
      const t = i / 499;
      return [0.1 + 0.8 * t, 0.5 + 0.3 * Math.sin(t * 12)] as [number, number];
    });
    const stroke = simplified({ width: 0.03, points }, 16 / 9);
    expect(stroke.points.length).toBeLessThanOrEqual(64);
    expect(stroke.points.length).toBeGreaterThanOrEqual(10);
    expect(stroke.points[0]).toEqual(points[0]);
    expect(stroke.points.at(-1)).toEqual(points.at(-1));
    expect(strokeValid(stroke)).toBe(true);
    const tap = simplified({ width: 0.5, points: [[1.2, -0.1]] });
    expect(tap.points).toHaveLength(2);
    expect(strokeValid(tap)).toBe(true);
  });

  it("widen their bounds by half their width", () => {
    const bounds = strokeBounds({ width: 0.02, points: [[0.3, 0.1], [0.48, 0.22]] }, 16 / 9);
    expect(bounds.x).toBeCloseTo(0.29, 9);
    expect(bounds.w).toBeCloseTo(0.2, 9);
    expect(bounds.y).toBeCloseTo(0.1 - (0.01 * 16) / 9, 9);
  });
});

describe("the wire", () => {
  it("is what send takes, and reads back", () => {
    let d = draft();
    d = add(d, { blob: video.id, note: "slower", time: { start: 5000, end: 7500 } });
    d = add(d, { blob: photo.id, note: "axis", region: { stroke: { width: 0.02, points: [[0.3, 0.1], [0.32, 0.12]] } }, voice: { id: "v", mime: "audio/webm", size: 1 } });
    const wire = d.marks.map(wireMark);
    expect(wire).toEqual([
      { number: 1, blob: "m-video", note: "slower", start_ms: 5000, end_ms: 7500 },
      { number: 2, blob: "m-photo", note: "axis", stroke: { width: 0.02, points: [[0.3, 0.1], [0.32, 0.12]] } },
    ]);
    const back = numberedDraft(wire.map(fromWireMark));
    expect(back.marks.map(wireMark)).toEqual(wire);
  });

  it("drafts round-trip through JSON", () => {
    let d = add(draft(), { blob: video.id, note: "a", time: { at: 1 }, region: rect });
    d = { ...d, text: "Fix these" };
    expect(JSON.parse(JSON.stringify(d))).toEqual(d);
  });
});

describe("times", () => {
  it("read", () => {
    expect(markTime(3200)).toBe("0:03.2");
    expect(markTime(3_723_500)).toBe("1:02:03.5");
    expect(markDuration(12_480)).toBe("0:12");
    expect(markDuration(59_600)).toBe("1:00");
  });

  it("stop a frame before the end", () => {
    expect(VideoFrames.last(6, 6000, 30)).toBeCloseTo(6 - 0.5 / 30, 9);
    expect(VideoFrames.last(6.02, 5980, 25)).toBeCloseTo(5.98 - 0.02, 9);
    expect(VideoFrames.last(0, 4000, 30)).toBeCloseTo(4 - 0.5 / 30, 9);
    expect(VideoFrames.clamp(-1, 6, 6000, 30)).toBe(0);
    expect(VideoFrames.clamp(2.5, 6, 6000, 30)).toBe(2.5);
  });

  it("pause on the frame showing, and play again from the start at the end", () => {
    expect(VideoFrames.paused(1.05, 6, 6000, 30)).toBeCloseTo(31.5 / 30, 9);
    expect(VideoFrames.paused(31 / 30, 6, 6000, 30)).toBeCloseTo(31.5 / 30, 9);
    expect(VideoFrames.paused(6, 6, 6000, 30)).toBeCloseTo(6 - 0.5 / 30, 9);
    expect(VideoFrames.playStart(2.5, 6, 6000, 30)).toBe(2.5);
    expect(VideoFrames.playStart(6 - 1 / 30, 6, 6000, 30)).toBe(0);
    expect(VideoFrames.playStart(6 - 2 / 30, 6, 6000, 30)).toBeCloseTo(6 - 2 / 30, 9);
    expect(VideoFrames.playStart(1, 0, undefined, 30)).toBe(1);
  });
});

describe("recordings", () => {
  const clip = (seconds: number, bytes = 1000) => ({ id: crypto.randomUUID(), mime: "audio/webm", size: bytes, duration: seconds });
  it("are checked together", () => {
    let d = newDraft("1", "t", ["m-a"]);
    for (let i = 0; i < 3; i++) d = add(d, { blob: "m-a", region: { rect: { x: 0, y: 0, w: 0.1, h: 0.1 } }, voice: clip(290) });
    expect(voiceProblem(d, 900)).toBeUndefined();
    d = { ...d, replyVoice: clip(60) };
    expect(voiceProblem(d, 900)).toBe("The recordings come to 15:30; one send takes at most 15:00. Shorten or delete some.");
    expect(voiceProblem(d, 1200)).toBeUndefined();
    d = { ...d, replyVoice: clip(10, 17 * 1024 * 1024) };
    expect(voiceProblem(d, 900)).toBe("The recordings are larger than one send takes. Shorten or delete some.");
    expect(wireMark(d.marks[0])).not.toHaveProperty("voice");
  });

  it("a spoken reply carries its clip and no text", () => {
    const marks = [{ id: "a", number: 1, blob: "m-a", note: "", seq: 1, region: rect, voice: clip(2) }];
    expect(sendVoices({ marks }).map((v) => v.mark)).toEqual([1]);
    expect(sentText({ text: " Fix ", replyVoice: undefined })).toBe("Fix");
    const replyVoice = clip(3);
    expect(sendVoices({ marks, replyVoice }).map((v) => v.mark)).toEqual([1, undefined]);
    expect(sentText({ text: " Fix ", replyVoice })).toBe("");
  });
});

describe("a marks session is one reply", () => {
  let n = 0;
  const message = (id: string, from: Message["from"] = "agent", text = "", blobs: string[] = [], history = false): Message => ({
    id,
    from,
    ts: ++n,
    kind: blobs.length ? (blobs.length > 1 ? "album" : blobs[0].startsWith("v") ? "video" : "image") : "text",
    text,
    format: "plain",
    bold: [],
    buttons: [],
    replyPrompt: false,
    blobs: blobs.map((b) => ({ id: b, mime: b.startsWith("v") ? "video/mp4" : "image/png", size: 1 })),
    ...(history ? { history: true, kind: "text" as const } : {}),
  });

  it("each reply is its own group", () => {
    const groups = markGroups([
      message("1", "owner", "Make two cuts"),
      message("2", "agent", "First cut"),
      message("3", "agent", "", ["p1"]),
      message("4", "agent", "", ["v1"]),
      message("5", "agent", "Second cut"),
      message("6", "agent", "", ["p2"]),
      message("7", "agent", "", ["v2"]),
    ]);
    expect(["2", "3", "4"].map((id) => groups.get(id))).toEqual(["2", "2", "2"]);
    expect(["5", "6", "7"].map((id) => groups.get(id))).toEqual(["5", "5", "5"]);
  });

  it("a reply's labelled audio files stay with it", () => {
    const labelled = { ...message("3", "agent", "soft"), kind: "audio" as const, blobs: [{ id: "m-a1", mime: "audio/wav", size: 1 }] };
    const plain = { ...message("4"), kind: "audio" as const, blobs: [{ id: "m-a2", mime: "audio/mpeg", size: 1 }] };
    const groups = markGroups([message("1", "agent", "Samples"), message("2", "agent", "", ["v1"]), labelled, plain, message("5", "agent", "Next")]);
    expect(["2", "3", "4"].map((id) => groups.get(id))).toEqual(["1", "1", "1"]);
    expect(groups.get("5")).toBe("5");
  });

  it("progress or another sender ends a group", () => {
    const groups = markGroups([
      message("1", "agent", "Here it is"),
      message("2", "agent", "", ["p1"]),
      message("3", "agent", "Still rendering the second"),
      message("4", "agent", "", ["v1"]),
      message("5", "owner", "", ["p9"]),
      message("6", "agent", "", ["v2"]),
    ]);
    expect(groups.get("2")).toBe("1");
    expect(groups.get("4")).toBe("3");
    expect(groups.get("5")).toBe("5");
    expect(groups.get("6")).toBe("6");
  });

  it("a history copy holds its own media", () => {
    const groups = markGroups([message("1", "agent", "Old cut", ["p1", "v1"], true), message("2", "agent", "", ["p2"], true), message("3", "agent", "Newer", ["v3"], true)]);
    expect([groups.get("1"), groups.get("2"), groups.get("3")]).toEqual(["1", "2", "3"]);
  });
});

/** The state a fixture's frames leave. */
function replay(fixture: { frames: unknown[] }) {
  let state = emptyState();
  for (const frame of fixture.frames) state = apply(state, frame)[0];
  return state;
}

describe("server fixtures", () => {
  it("a live reply's photo, video, and audio are one session", () => {
    const items = mediaItems(replay(mediaFixture).messages.t1);
    expect(items.map((i) => i.blob.mime)).toEqual(["image/png", "video/mp4", "audio/wav"]);
    expect(new Set(items.map((i) => i.group))).toEqual(new Set(["401"]));
    expect(items.map((i) => i.message)).toEqual(["402", "403", "404"]);
  });

  it("a history copy is a session of its own media", () => {
    const items = mediaItems(replay(historyFixture).messages.t1);
    expect(items.map((i) => [i.message, i.group, i.blob.mime])).toEqual([
      ["350", "350", "image/png"],
      ["350", "350", "video/mp4"],
      ["350", "350", "audio/wav"],
    ]);
  });

  it("a marked send reads back as numbered marks with its pictures planned", () => {
    const state = replay(voiceFixture);
    const owner = state.messages.t1.find((m) => m.marks?.length)!;
    const marks = owner.marks!.map(fromWireMark);
    const d = numberedDraft(marks, (owner.marked ?? []).filter((b) => b.mime.startsWith("audio/")).map((b) => b.id));
    // A frame mark on the video makes a picture; the audio segment none.
    expect(markPictures(d)).toEqual([{ blob: "m-22222222222222222222222222222222", timeMs: 500, numbers: [1] }]);
    const media = (owner.marked ?? []).map((b) => ({ id: b.id, mime: b.mime, size: b.size, durationMs: b.duration_ms }));
    expect(draftProblem({ ...d, blobs: media.map((b) => b.id) }, media)).toBeUndefined();
    expect(owner.spoken?.[0].transcript).toBe("slow this down");
  });
});
