import { describe, expect, it } from "vitest";
import { type DraftMark, addedCue, editHint, editText, editTitle, editedMark, addedHint, cueHeading, cueMark, cueProblem, cueSendProblem, cueTable, cueWords, hintText, lengthHint } from "./cues";
import { type MarkDraft, addMark, cueMark as cueMarkOn, fromWireMark, newDraft, setCue, wireMark } from "./marks";
import type { Cue } from "./vtt";
import type * as Wire from "./wire";

const video = "m-22222222222222222222222222222222";
const narration = "m-44444444444444444444444444444444";
const onscreen = "m-55555555555555555555555555555555";

const narrationCues: Cue[] = [
  { number: 1, startMs: 0, endMs: 2500, text: "Most people who hate them never drove one." },
  { number: 2, startMs: 3000, endMs: 5400, text: "Scroll the comments on any post." },
  { number: 3, startMs: 8200, endMs: 10900, text: "Most people never even drove one." },
];
const onscreenCues: Cue[] = [
  { number: 1, startMs: 0, endMs: 2500, text: "50% OFF" },
  { number: 2, startMs: 9000, endMs: 12000, text: "Link" },
];
const cues: Record<string, Cue[]> = { [narration]: narrationCues, [onscreen]: onscreenCues };

/** The message the fixture sends: its marks, the video it marks, and its spoken notes. */
const fixture = Object.values(import.meta.glob<{ frames: { type: string; message?: Wire.Message }[] }>("../../../fixtures/app/media-subtitles.json", { eager: true, import: "default" }))[0];
const sent: Wire.Message = fixture.frames.find((f) => f.type === "message")!.message!;
const blob: Wire.BlobRef = sent.marked![0];

/** A cue mark the kit made, set on a draft of the editor's: one per cue, adds their own. */
function set(draft: MarkDraft, mark: Wire.Mark | undefined, editing?: string, spoken = false): MarkDraft {
  const made = mark ? fromWireMark(mark) : undefined;
  const [next] = setCue(draft, made && { blob: made.blob, note: made.note, time: made.time, cue: made.cue, ...(spoken ? { voice: { id: "v", mime: "audio/webm", size: 1, duration: 1 } } : {}) }, editing);
  return next;
}

function draft(): MarkDraft {
  let d = newDraft("550", "t1", [video]);
  const n = narrationCues;
  d = set(d, cueMark({ video, track: narration, cue: n[2], edit: "change", text: "Most never drove one." }));
  d = set(d, cueMark({ video, track: narration, cue: n[0], edit: "remove", note: "too much" }));
  d = set(d, addedCue({ video, track: narration, cues: n, atMs: 11500, text: "Link in bio." }));
  d = set(d, cueMark({ video, track: onscreen, cue: onscreenCues[0], edit: "change", text: " 40% OFF " }));
  d = set(d, cueMark({ video, track: narration, cue: n[1], spoken: true }), undefined, true);
  return d;
}

/** The checks the editor makes on a send's cue marks: each cue mark, then across the send. */
function cueMarksProblem(marks: Wire.Mark[], media: Wire.BlobRef[], table: Record<string, Cue[]>, spoken: number[] = []): string | undefined {
  for (const mark of marks.filter((m) => m.track !== undefined)) {
    const problem = cueProblem(mark, media.find((b) => b.id === mark.blob), mark.track ? table[mark.track] : undefined, spoken.includes(mark.number));
    if (problem) return problem;
  }
  return cueSendProblem(marks, media, table);
}

const wire = (d: MarkDraft) => d.marks.map(wireMark);
const spokenOf = (d: MarkDraft) => d.marks.filter((m) => m.voice).map((m) => m.number);

describe("cue edits into marks", () => {
  it("send exactly as the fixture", () => {
    const d = draft();
    expect(wire(d)).toEqual(sent.marks);
    expect(cueMarksProblem(wire(d), [blob], cues, spokenOf(d))).toBeUndefined();
    expect(spokenOf(d)).toEqual(sent.spoken!.map((s) => s.mark));
  });

  it("only make marks of changed cues", () => {
    const cue = narrationCues[1];
    // Edited back to what it says (lines trimmed): no mark.
    expect(cueMark({ video, track: narration, cue, edit: "change", text: "Scroll the comments on any post. " })).toBeUndefined();
    expect(cueMark({ video, track: narration, cue, edit: "change", text: "" })).toBeUndefined();
    // With a note it is a note alone.
    const note = cueMark({ video, track: narration, cue, edit: "change", text: cue.text, note: "slower" })!;
    expect([note.cue, note.cue_edit, note.suggest]).toEqual([2, undefined, undefined]);
    expect(cueMark({ video, track: narration, cue })).toBeUndefined();
    expect(addedCue({ video, track: narration, cues: narrationCues, atMs: 4000, text: "  " })).toBeUndefined();
    // At the play head: after the last cue starting at or before it.
    expect(addedCue({ video, track: narration, cues: narrationCues, atMs: 6000, text: "New" })!.cue).toBe(2);
    expect(addedCue({ video, track: narration, cues: narrationCues, atMs: 0, text: "First" })!.cue).toBe(1);
  });

  it("check what Muxscope checks first", () => {
    const base = wire(draft());
    const spoken = [5];
    const check = (marks: Wire.Mark[], media = [blob], table: Record<string, Cue[]> = cues) => cueMarksProblem(marks, media, table, spoken);
    const edit = (index: number, fields: Partial<Wire.Mark>) => base.map((m, i) => (i === index ? { ...m, ...fields } : m));
    expect(check(edit(0, { end_ms: 10800 }))).toBe("Mark 1 has its cue's times wrong.");
    expect(check(edit(0, { at_ms: 8200 }))).toBe("Mark 1 has its cue's times wrong.");
    expect(check(edit(0, { suggest: "Most people never even drove one." }))).toBe("Mark 1: that cue already says this.");
    expect(check(edit(0, { suggest: "a\u0007" }))).toBe("Mark 1's wording has a control character.");
    expect(check(edit(0, { suggest: "1\n2\n3\n4\n5\n6\n7\n8\n9" }))).toBe("Mark 1's wording is more than 8 lines.");
    expect(check(edit(0, { suggest: "a".repeat(1001) }))).toBe("Mark 1's wording is longer than 1000 characters.");
    expect(check(edit(0, { rect: { x: 0, y: 0, w: 0.1, h: 0.1 } }))).toBe("Mark 1: a cue mark has no place on the picture.");
    expect(check(edit(1, { suggest: "x" }))).toBe("Mark 2 removes a cue and suggests wording.");
    expect(check(edit(2, { at_ms: 8000 }))).toBe("Mark 3 adds a cue outside the video.");
    expect(check(edit(2, { at_ms: 12481 }))).toBe("Mark 3 adds a cue outside the video.");
    expect(check(edit(2, { cue: 4 }))).toBe("Mark 3 adds a cue at no time.");
    expect(check(edit(0, { cue: 4 }))).toBe("Mark 1 is on a cue that isn't there.");
    expect(cueMarksProblem(base, [blob], cues, [])).toBe("Mark 5 needs a note.");
    // Two marks on one cue.
    expect(check([...base, { number: 6, blob: video, note: "and this", start_ms: 8200, end_ms: 10900, track: narration, cue: 3 }])).toBe("Mark 6 is a second mark on the same cue.");
    // Several adds after one cue are fine.
    expect(check([...base, addedCue({ video, track: narration, cues: narrationCues, atMs: 11800, text: "Follow." })!].map((m, i) => ({ ...m, number: i + 1 })))).toBeUndefined();
    // A track the video no longer keeps.
    const gone = { ...blob, subtitles: blob.subtitles!.map((t) => (t.id === onscreen ? { ...t, cues: 0 } : t)) };
    expect(check(base, [gone])).toBe("Mark 4 is on subtitles that are gone.");
    expect(check(base, [])).toBe("Mark 1 is on media that is gone.");
    // Not loaded yet.
    expect(check(base, [blob], {})).toBe("Mark 1's subtitles haven't loaded yet.");
  });

  it("check the size at 48 KiB", () => {
    const long = "Ж".repeat(1000);
    const many: Cue[] = Array.from({ length: 20 }, (_, i) => ({ number: i + 1, startMs: (i + 1) * 400, endMs: (i + 1) * 400 + 300, text: '"'.repeat(1000) }));
    const wide = { ...blob, subtitles: blob.subtitles!.map((t) => (t.id === narration ? { ...t, cues: 20 } : t)) };
    const marks = many.map((cue, i): Wire.Mark => ({ number: i + 1, blob: video, note: long, start_ms: cue.startMs, end_ms: cue.endMs, track: narration, cue: cue.number, cue_edit: "change", suggest: long }));
    expect(cueMarksProblem(marks, [wide], { [narration]: many })).toBe("Too much for one message; send fewer marks.");
    // A plain few fit.
    expect(cueSendProblem(wire(draft()), [blob], cues)).toBeUndefined();
  });

  it("keep one mark per cue on the editor's draft, and words edited back are none", () => {
    const v = "m-v";
    const t = "m-t";
    const cue: Cue = { number: 2, startMs: 1000, endMs: 2000, text: "Old words" };
    let d = newDraft("1", "t", [v]);
    d = set(d, cueMark({ video: v, track: t, cue, edit: "change", text: "New words" }));
    const first = d.marks[0].id;
    d = set(d, cueMark({ video: v, track: t, cue, edit: "change", text: "Newer words" }));
    expect(d.marks.map((m) => [m.id, m.cue?.suggest])).toEqual([[first, "Newer words"]]);
    // A remove on the same cue replaces it, keeping a spoken note.
    d = { ...d, marks: d.marks.map((m) => ({ ...m, voice: { id: "v", mime: "audio/webm", size: 1 } })) };
    d = set(d, cueMark({ video: v, track: t, cue, edit: "remove" }));
    expect(d.marks.map((m) => [m.cue?.edit, !!m.voice])).toEqual([["remove", true]]);
    // Adds are their own marks.
    d = set(d, addedCue({ video: v, track: t, cues: [cue], atMs: 2500, text: "After" }));
    d = set(d, addedCue({ video: v, track: t, cues: [cue], atMs: 2700, text: "After that" }));
    expect(d.marks.length).toBe(3);
    // Edited back to the text with no note: no mark at all.
    d = set(d, cueMark({ video: v, track: t, cue, edit: "change", text: "Old words" }), d.marks[0].id);
    expect(d.marks.length).toBe(2);
    expect(cueMarkOn(d, v, t, 2)).toBeUndefined();
    // An add edited to nothing goes.
    d = set(d, undefined, d.marks[1].id);
    expect(d.marks.map((m) => [m.number, m.cue?.suggest])).toEqual([[1, "After"]]);
  });

  it("number a video's cue marks after its frame marks, in the order made", () => {
    let d = newDraft("1", "t", [video, "m-other"]);
    d = set(d, { number: 0, blob: video, note: "", start_ms: 8200, end_ms: 10900, track: narration, cue: 3 });
    [d] = addMark(d, { blob: video, note: "a", time: { at: 9000 } });
    [d] = addMark(d, { blob: "m-other", note: "b", time: { at: 100 } });
    d = set(d, { number: 0, blob: video, note: "", start_ms: 0, end_ms: 2500, track: narration, cue: 1 });
    [d] = addMark(d, { blob: video, note: "c", time: { at: 1000 } });
    expect(d.marks.map((m) => [m.number, m.cue?.cue ?? m.note])).toEqual([
      [1, "c"],
      [2, "a"],
      [3, 3],
      [4, 1],
      [5, "b"],
    ]);
  });

  it("table a track two videos share once", () => {
    const track = { id: "m-t", file_name: "a.narration.srt", role: "narration" as const, label: "Narration", cues: 1 };
    const cue: Cue = { number: 1, startMs: 0, endMs: 1000, text: "Hi" };
    const first = { id: "m-v1", mime: "video/mp4", size: 1, duration_ms: 2000, subtitles: [track, { ...track, file_name: "b.narration.srt" }] };
    const second = { id: "m-v2", mime: "video/mp4", size: 1, duration_ms: 2000, subtitles: [track] };
    const table = cueTable([first, second], { "m-t": [cue] });
    expect(table).toEqual({ "m-t": [cue] });
    const marks: Wire.Mark[] = [
      { number: 1, blob: first.id, note: "", start_ms: 0, end_ms: 1000, track: "m-t", cue: 1, cue_edit: "change", suggest: "Hello" },
      { number: 2, blob: second.id, note: "", start_ms: 0, end_ms: 1000, track: "m-t", cue: 1, cue_edit: "change", suggest: "Hey" },
    ];
    expect(cueMarksProblem(marks, [first, second], table)).toBeUndefined();
  });

  it("start an added cue within the video", () => {
    const last: Cue = { number: 2, startMs: 9000, endMs: 13000, text: "Bye" };
    const all = [{ number: 1, startMs: 0, endMs: 9000, text: "Hi" }, last];
    const mark = addedCue({ video: "m-v", track: "m-t", cues: all, atMs: last.endMs, text: "Follow us", after: 2, durationMs: 12480 })!;
    expect(mark.at_ms).toBe(12480);
    const v = { id: "m-v", mime: "video/mp4", size: 1, duration_ms: 12480, subtitles: [{ id: "m-t", file_name: "v.narration.srt", role: "narration" as const, label: "Narration", cues: 2 }] };
    expect(cueMarksProblem([{ ...mark, number: 1 }], [v], { "m-t": all })).toBeUndefined();
  });
});

describe("the length hint", () => {
  const cue: Cue = { number: 1, startMs: 1000, endMs: 3000, text: "Twenty scalars here." };
  it("takes the cue's rate", () => {
    const same = lengthHint(cue, "Twenty scalars here.")!;
    expect(same.estimate).toBeCloseTo(2, 9);
    expect(same.own).toBe(2);
    expect(same.long).toBe(false);
    expect(hintText(same)).toBe("≈ 2.0 s / 2.0 s");
    // Amber past 2 × 1.2 + 0.3 = 2.7 s: 27 scalars is just inside, 28 past.
    expect(lengthHint(cue, "a".repeat(27))!.long).toBe(false);
    expect(lengthHint(cue, "a".repeat(28))!.long).toBe(true);
    // Scalars, not characters: a family emoji is five.
    expect(lengthHint(cue, "👨‍👩‍👧")!.estimate).toBeCloseTo(0.5, 9);
    expect(lengthHint({ ...cue, text: "" }, "x")).toBeUndefined();
  });
  it("gives an added cue the track's median rate, never long", () => {
    const track: Cue[] = [10, 20, 40].map((n, i) => ({ number: i + 1, startMs: i * 1000, endMs: (i + 1) * 1000, text: "a".repeat(n) }));
    const hint = addedHint("b".repeat(100), track)!;
    expect(hint.estimate).toBeCloseTo(5, 9);
    expect(hint.own).toBeUndefined();
    expect(hint.long).toBe(false);
    expect(hintText(hint)).toBe("≈ 5.0 s");
    expect(addedHint("x", [])).toBeUndefined();
  });
});

describe("a sent cue mark", () => {
  const track = (id: string) => blob.subtitles!.find((t) => t.id === id);
  const current = (mark: Wire.Mark) => cues[mark.track!]?.find((c) => c.number === mark.cue)?.text;
  it("says what it does, on which track and cue, and the words", () => {
    const lines = sent.marks!.map((mark) => [cueHeading(mark, track(mark.track!)), cueWords(mark, current(mark))]);
    expect(lines).toEqual([
      ["Change narration cue 3 · Narration", "“Most people never even drove one.” → “Most never drove one.”"],
      ["Remove narration cue 1 · Narration", "“Most people who hate them never drove one.”"],
      ["New narration cue after 3, at 0:11.5 · Narration", "“Link in bio.”"],
      ["Change on-screen text cue 1 · On-screen text · EN", "“50% OFF” → “40% OFF”"],
      ["Note on narration cue 2 · Narration", "“Scroll the comments on any post.”"],
    ]);
    // Before the track loads, and on a track no longer listed.
    expect(cueWords(sent.marks![0], undefined)).toBe("“Most never drove one.”");
    expect(cueHeading({ number: 1, blob: video, track: "m-x", cue: 0, cue_edit: "add", at_ms: 500 }, undefined)).toBe("New subtitle cue first, at 0:00.5");
  });
});

describe("the edit sheet", () => {
  const track = blob.subtitles![0];
  const cue = narrationCues[1];
  const base = { video, durationMs: 12480, track };
  it("titles and pre-fills each kind", () => {
    expect(editTitle({ ...base, kind: "change", cue })).toBe("Change cue 2");
    expect(editTitle({ ...base, kind: "add", cue })).toBe("New cue after 2");
    expect(editTitle({ ...base, kind: "add", atMs: 4200 })).toBe("New cue at 0:04.2");
    expect(editText({ ...base, kind: "change", cue })).toBe(cue.text);
    expect(editText({ ...base, kind: "add", cue })).toBe("");
    expect(hintText(editHint({ ...base, kind: "change", cue }, cue.text, narrationCues)!)).toBe("≈ 2.4 s / 2.4 s");
    expect(editHint({ ...base, kind: "note", cue }, "x", narrationCues)).toBeUndefined();
  });
  it("makes the mark each edit means", () => {
    // Added after a cue: where it ends, following it.
    expect(editedMark({ ...base, kind: "add", cue }, "Next", "", narrationCues)).toMatchObject({ cue: 2, at_ms: 5400, cue_edit: "add" });
    // At the play head: after the last cue starting by then.
    expect(editedMark({ ...base, kind: "add", atMs: 9000 }, "Here", "", narrationCues)).toMatchObject({ cue: 3, at_ms: 9000 });
    // A note on a changed cue keeps the change.
    const changed: DraftMark = { id: "x", seq: 1, mark: cueMark({ video, track: track.id, cue, edit: "change", text: "New" })! };
    expect(editedMark({ ...base, kind: "note", cue, mark: changed }, "", "slower", narrationCues)).toMatchObject({ cue_edit: "change", suggest: "New", note: "slower" });
    // A note alone, cut to 1,000 scalars.
    expect(editedMark({ ...base, kind: "note", cue }, "", "é".repeat(1200), narrationCues)!.note).toBe("é".repeat(1000));
    expect(editedMark({ ...base, kind: "note", cue }, "", " ", narrationCues)).toBeUndefined();
    // A spoken note keeps a note alone that has no typed one.
    expect(editedMark({ ...base, kind: "note", cue, mark: { id: "y", seq: 1, spoken: true, mark: cueMark({ video, track: track.id, cue, spoken: true })! } }, "", "", narrationCues)).toMatchObject({ cue: 2, note: "" });
  });
});
