// Cue edits into marks, the checks Muxscope makes before it takes them, and
// the rough length a new wording takes. The same as the iOS Kit's CueMarks.
import * as kit from "./rust";
import { type Cue, before, trackTitle } from "./vtt";
import type * as Wire from "./wire";

export type CueEdit = Wire.CueEdit;

/** A note's or wording's length as Muxscope counts it: Unicode scalars. */
export function scalars(text: string): number {
  let count = 0;
  for (const _ of text) count++;
  return count;
}

/** Control characters (Cc) but newline, as Muxscope refuses them. */
export function hasControl(text: string): boolean {
  return /[^\P{Cc}\n]/u.test(text);
}

export const MAX_NOTE = 1000;
export const MAX_LINES = 8;
export const MAX_MARKS = 20;
/** What Muxscope takes of the marks' typed parts. */
export const MAX_BYTES = 48 * 1024;

/** Wording as Muxscope compares it: each line trimmed, outer blank lines gone. */
export function normalized(text: string): string {
  return kit.subtitleNormalized(text);
}

/** Whether a mark is on a subtitle cue. */
export function isCueMark(mark: Wire.Mark): boolean {
  return mark.track !== undefined || mark.cue !== undefined || mark.cue_edit !== undefined || mark.suggest !== undefined;
}

/**
 * The mark for what the owner did to a cue, or undefined when it changes
 * nothing: text edited back to what it was, with no note, is no mark; with a
 * note it is a note alone. Numbered 0 until the draft numbers it.
 */
export function cueMark(args: { video: string; track: string; cue: Cue; edit?: Exclude<CueEdit, "add">; text?: string; note?: string; spoken?: boolean }): Wire.Mark | undefined {
  const { video, track, cue, edit } = args;
  const note = args.note ?? "";
  const change = kit.subtitleCueChange(edit, cue.text, args.text ?? "", note, !!args.spoken);
  if (!change) return undefined;
  const [kind, suggest] = change;
  const base: Wire.Mark = { number: 0, blob: video, note, start_ms: cue.startMs, end_ms: cue.endMs, track, cue: cue.number };
  return kind ? { ...base, cue_edit: kind as CueEdit, ...(suggest ? { suggest } : {}) } : base;
}

/**
 * An added cue at `atMs`, after cue `after`, else the last cue starting at or
 * before it. It starts within the video (`durationMs`): a track's cues may run
 * a little past the end, but a new cue can't.
 */
export function addedCue(args: { video: string; track: string; cues: Cue[]; atMs: number; text: string; note?: string; after?: number; durationMs?: number }): Wire.Mark | undefined {
  const suggested = normalized(args.text);
  if (suggested === "") return undefined;
  const atMs = args.durationMs !== undefined ? Math.min(args.atMs, args.durationMs) : args.atMs;
  return { number: 0, blob: args.video, note: args.note ?? "", at_ms: atMs, track: args.track, cue: args.after ?? before(args.cues, atMs), cue_edit: "add", suggest: suggested };
}

/** The loaded cues of every track `media` lists, by track: two videos may share a track, which is one entry. */
export function cueTable(media: Wire.BlobRef[], loaded: Record<string, Cue[] | undefined>): Record<string, Cue[]> {
  const table: Record<string, Cue[]> = {};
  for (const blob of media) {
    for (const track of blob.subtitles ?? []) {
      const cues = loaded[track.id];
      if (track.cues > 0 && !(track.id in table) && cues) table[track.id] = cues;
    }
  }
  return table;
}

/**
 * One cue mark against its video and that track's cues (undefined while
 * loading). `spoken` is whether it carries a spoken note.
 */
export function cueProblem(mark: Wire.Mark, blob: Wire.BlobRef | undefined, cues: Cue[] | undefined, spoken = false): string | undefined {
  if (!blob) return `Mark ${mark.number} is on media that is gone.`;
  return kit.subtitleCueProblem(JSON.stringify(mark), JSON.stringify(blob), cues && JSON.stringify(cues), spoken);
}

/** Across the send: one change, remove, or note per video, track and cue, and the size Muxscope takes. */
export function cueSendProblem(marks: Wire.Mark[], media: Wire.BlobRef[], cues: Record<string, Cue[]>): string | undefined {
  return kit.subtitleSendProblem(JSON.stringify(marks), JSON.stringify(media), JSON.stringify(cues));
}

/**
 * Every check on a send's cue marks, as Muxscope makes them: each cue mark,
 * then across the send. `spoken` are the numbers of marks with a spoken note.
 */
export function cueMarksProblem(marks: Wire.Mark[], media: Wire.BlobRef[], cues: Record<string, Cue[]>, spoken: number[] = []): string | undefined {
  if (marks.length === 0) return "Add a mark first.";
  if (marks.length > MAX_MARKS) return `At most ${MAX_MARKS} marks.`;
  for (const mark of marks) {
    if (!isCueMark(mark)) continue;
    // As the whole draft checks every mark's note first.
    if (scalars(mark.note ?? "") > MAX_NOTE) return `Mark ${mark.number}'s note is longer than ${MAX_NOTE} characters.`;
    if (hasControl(mark.note ?? "")) return `Mark ${mark.number}'s note has a control character.`;
    const problem = cueProblem(
      mark,
      media.find((blob) => blob.id === mark.blob),
      mark.track ? cues[mark.track] : undefined,
      spoken.includes(mark.number),
    );
    if (problem) return problem;
  }
  return cueSendProblem(marks, media, cues);
}

/**
 * A generous estimate of the marks block Muxscope renders from the typed
 * parts: each mark's line and notes, a cue's current and suggested text as
 * JSON strings, and each item's and track's header.
 */
export function renderedBytes(marks: Wire.Mark[], media: Wire.BlobRef[], cues: Record<string, Cue[]>): number {
  return kit.subtitleRenderedBytes(JSON.stringify(marks), JSON.stringify(media), JSON.stringify(cues));
}

// MARK: The editor's marks

/** A mark as the cue sheet takes it from the editor: its handle, when it was made, and whether it has a spoken note. */
export interface DraftMark {
  id: string;
  seq: number;
  mark: Wire.Mark;
  spoken?: boolean;
}

// MARK: The length hint

/** A rough length for new wording, from how fast the cue was read. Client only. */
export interface LengthHint {
  /** Seconds the new text would take. */
  estimate: number;
  /** The cue's own seconds; undefined for an added cue. */
  own?: number;
  /** Longer than the cue has room for: past its length × 1.2 + 0.3 s. */
  long: boolean;
  /** "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue. */
  text: string;
}

/** For a changed cue: its rate applied to the new text. */
export function lengthHint(cue: Cue, text: string): LengthHint | undefined {
  return readHint(kit.subtitleHint(JSON.stringify(cue), text));
}

/** For an added cue: the track's median rate; never long. */
export function addedHint(text: string, cues: Cue[]): LengthHint | undefined {
  return readHint(kit.subtitleAddedHint(text, JSON.stringify(cues)));
}

function readHint(json: string | undefined): LengthHint | undefined {
  if (json === undefined) return undefined;
  const { estimate, own, long, text } = JSON.parse(json) as { estimate: number; own: number | null; long: boolean; text: string };
  return { estimate, ...(own !== null ? { own } : {}), long, text };
}

/** "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue. */
export function hintText(hint: LengthHint): string {
  return hint.text;
}

// MARK: How a sent cue mark reads

/** `0:03.2`, `1:02:03.5`: tenths are enough to read. */
export function markTime(ms: number): string {
  const tenths = Math.floor(Math.max(0, ms) / 100);
  const seconds = Math.floor(tenths / 10);
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`}.${tenths % 10}`;
}

/** "Change narration cue 3", "New narration cue after 3, at 0:11.5", "Note on narration cue 2", then " · Narration". */
export function cueHeading(mark: Wire.Mark, track: Wire.Subtitle | undefined): string {
  const heading = kit.subtitleCueHeading(mark.cue_edit, mark.cue ?? 0, track?.role, mark.cue_edit === "add" ? mark.at_ms : undefined);
  return track ? `${heading} · ${trackTitle(track)}` : heading;
}

/** The cue's words now and the suggestion: "“now” → “then”"; a new cue's words; a removed or noted cue's words. */
export function cueWords(mark: Wire.Mark, current: string | undefined): string | undefined {
  return kit.subtitleCueWords(mark.cue_edit, mark.cue_edit === "add" ? undefined : current, mark.suggest) || undefined;
}

// MARK: The edit sheet

/** A note cut to what Muxscope takes, by scalars. */
export function fitted(note: string): string {
  return scalars(note) > MAX_NOTE ? [...note].slice(0, MAX_NOTE).join("") : note;
}

export type CueEditKind = "change" | "remove" | "add" | "note";

/** What the owner is doing to a cue in the edit sheet. */
export interface CueEditing {
  video: string;
  /** The video's length: an added cue starts within it. */
  durationMs?: number;
  kind: CueEditKind;
  track: Wire.Subtitle;
  /** The cue changed, removed, noted, or followed; undefined for an add at the play head. */
  cue?: Cue;
  /** Where an added cue starts. */
  atMs?: number;
  /** The mark being edited, if there is one. */
  mark?: DraftMark;
}

/** Where an added cue starts: at the play head, or where the cue it follows ends. */
export function editStart(editing: CueEditing): number {
  return editing.atMs ?? editing.cue?.endMs ?? 0;
}

/** The sheet's title: "Change cue 3", "New cue after 3", "New cue at 0:04.2". */
export function editTitle(editing: CueEditing): string {
  const n = editing.cue?.number ?? 0;
  switch (editing.kind) {
    case "change":
      return `Change cue ${n}`;
    case "remove":
      return `Remove cue ${n}`;
    case "note":
      return `Note on cue ${n}`;
    case "add":
      return editing.cue ? `New cue after ${editing.cue.number}` : `New cue at ${markTime(editStart(editing))}`;
  }
}

/** The words the sheet starts with: the mark's suggestion, else the cue's own for a change. */
export function editText(editing: CueEditing): string {
  return editing.mark?.mark.suggest ?? (editing.kind === "change" ? (editing.cue?.text ?? "") : "");
}

/** The rough new length the sheet shows, for a change or an add. */
export function editHint(editing: CueEditing, text: string, cues: Cue[]): LengthHint | undefined {
  if (editing.kind === "change") return editing.cue ? lengthHint(editing.cue, text) : undefined;
  if (editing.kind === "add") return addedHint(text, cues);
  return undefined;
}

/**
 * What a cue edit makes: a change only when the words differ, a note alone
 * when they don't but there is a note, nothing otherwise.
 */
export function editedMark(editing: CueEditing, text: string, typed: string, cues: Cue[]): Wire.Mark | undefined {
  const note = fitted(typed);
  const spoken = !!editing.mark?.spoken;
  const { video } = editing;
  const track = editing.track.id;
  const cue = editing.cue;
  switch (editing.kind) {
    case "change":
      return cue && cueMark({ video, track, cue, edit: "change", text, note, spoken });
    case "remove":
      return cue && cueMark({ video, track, cue, edit: "remove", note });
    case "note":
      // A note on a changed or removed cue sits beside that suggestion, never in its place.
      if (editing.mark?.mark.cue_edit) return { ...editing.mark.mark, note };
      return cue && cueMark({ video, track, cue, note, spoken });
    case "add":
      return addedCue({ video, track, cues, atMs: editStart(editing), text, note, after: editing.cue?.number ?? editing.mark?.mark.cue, durationMs: editing.durationMs });
  }
}
