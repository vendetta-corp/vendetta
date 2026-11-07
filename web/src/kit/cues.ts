// Cue edits into marks, the checks Muxscope makes before it takes them, and
// the rough length a new wording takes. The same as the iOS Kit's CueMarks.
import { type Cue, before, roleWords, trackTitle, trimLines, trimSpaces } from "./vtt";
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
  return trimLines(text.replaceAll("\r\n", "\n").split("\n").map(trimSpaces).join("\n"));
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
  const hasNote = note.trim() !== "" || !!args.spoken;
  const base: Wire.Mark = { number: 0, blob: video, note, start_ms: cue.startMs, end_ms: cue.endMs, track, cue: cue.number };
  if (edit === "change") {
    const suggested = normalized(args.text ?? "");
    if (suggested === normalized(cue.text) || suggested === "") return hasNote ? base : undefined;
    return { ...base, cue_edit: "change", suggest: suggested };
  }
  if (edit === "remove") return { ...base, cue_edit: "remove" };
  return hasNote ? base : undefined;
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

/** A suggestion as Muxscope takes it. */
function suggestionProblem(text: string | undefined, number: number): string | undefined {
  if (!text) return `Mark ${number} needs the suggested wording.`;
  if (scalars(text) > MAX_NOTE) return `Mark ${number}'s wording is longer than ${MAX_NOTE} characters.`;
  if (text.split("\n").length > MAX_LINES) return `Mark ${number}'s wording is more than ${MAX_LINES} lines.`;
  if (hasControl(text)) return `Mark ${number}'s wording has a control character.`;
  return undefined;
}

/**
 * One cue mark against its video and that track's cues (undefined while
 * loading). `spoken` is whether it carries a spoken note.
 */
export function cueProblem(mark: Wire.Mark, blob: Wire.BlobRef | undefined, cues: Cue[] | undefined, spoken = false): string | undefined {
  const number = mark.number;
  if (!blob) return `Mark ${number} is on media that is gone.`;
  const note = mark.note ?? "";
  if (scalars(note) > MAX_NOTE) return `Mark ${number}'s note is longer than ${MAX_NOTE} characters.`;
  if (hasControl(note)) return `Mark ${number}'s note has a control character.`;
  const kept = blob.mime.startsWith("video/") && (blob.subtitles ?? []).some((track) => track.id === mark.track && track.cues > 0);
  if (!kept || mark.cue === undefined) return `Mark ${number} is on subtitles that are gone.`;
  if (mark.rect || mark.stroke) return `Mark ${number}: a cue mark has no place on the picture.`;
  if (!cues) return `Mark ${number}'s subtitles haven't loaded yet.`;
  if (mark.cue_edit === "add") {
    if (mark.cue < 0 || mark.cue > cues.length || mark.at_ms === undefined || mark.start_ms !== undefined || mark.end_ms !== undefined) {
      return `Mark ${number} adds a cue at no time.`;
    }
    const earliest = mark.cue === 0 ? 0 : cues[mark.cue - 1].startMs;
    if (mark.at_ms < earliest || mark.at_ms > (blob.duration_ms ?? Infinity)) return `Mark ${number} adds a cue outside the video.`;
    return suggestionProblem(mark.suggest, number);
  }
  if (mark.cue < 1 || mark.cue > cues.length) return `Mark ${number} is on a cue that isn't there.`;
  const cue = cues[mark.cue - 1];
  if (mark.at_ms !== undefined || mark.start_ms !== cue.startMs || mark.end_ms !== cue.endMs) return `Mark ${number} has its cue's times wrong.`;
  switch (mark.cue_edit) {
    case "change": {
      const problem = suggestionProblem(mark.suggest, number);
      if (problem) return problem;
      // Muxscope compares exactly; the app sends wording trimmed as it compares.
      if (mark.suggest === cue.text || normalized(mark.suggest ?? "") === normalized(cue.text)) return `Mark ${number}: that cue already says this.`;
      return undefined;
    }
    case "remove":
      return mark.suggest !== undefined ? `Mark ${number} removes a cue and suggests wording.` : undefined;
    default:
      if (mark.suggest !== undefined) return `Mark ${number} suggests wording but says nothing to do with it.`;
      if (note.trim() === "" && !spoken) return `Mark ${number} needs a note.`;
      return undefined;
  }
}

/** Across the send: one change, remove, or note per video, track and cue, and the size Muxscope takes. */
export function cueSendProblem(marks: Wire.Mark[], media: Wire.BlobRef[], cues: Record<string, Cue[]>): string | undefined {
  const seen = new Set<string>();
  for (const mark of marks) {
    if (!isCueMark(mark) || mark.cue_edit === "add") continue;
    const key = `${mark.blob} ${mark.track} ${mark.cue}`;
    if (seen.has(key)) return `Mark ${mark.number} is a second mark on the same cue.`;
    seen.add(key);
  }
  if (renderedBytes(marks, media, cues) > MAX_BYTES) return "Too much for one message; send fewer marks.";
  return undefined;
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

/** A string's bytes as a JSON string, as Swift's encoder writes it (`/` escaped), and a margin. */
function quoted(text: string): number {
  return new TextEncoder().encode(JSON.stringify(text)).length + (text.match(/\//g)?.length ?? 0) + 16;
}

function utf8(text: string | undefined): number {
  return text ? new TextEncoder().encode(text).length : 0;
}

/**
 * A generous estimate of the marks block Muxscope renders from the typed
 * parts: each mark's line and notes, a cue's current and suggested text as
 * JSON strings, and each item's and track's header.
 */
export function renderedBytes(marks: Wire.Mark[], media: Wire.BlobRef[], cues: Record<string, Cue[]>): number {
  const subtitle = (id: string) => {
    for (const blob of media) {
      const found = blob.subtitles?.find((track) => track.id === id);
      if (found) return found;
    }
    return undefined;
  };
  let bytes = 700;
  for (const blob of new Set(marks.map((mark) => mark.blob))) bytes += 400 + utf8(media.find((b) => b.id === blob)?.file_name) * 2;
  for (const track of new Set(marks.flatMap((mark) => (mark.track !== undefined && mark.cue !== undefined ? [mark.track] : [])))) {
    const found = subtitle(track);
    bytes += 500 + (utf8(found?.label) + utf8(found?.file_name)) * 3;
  }
  for (const mark of marks) {
    bytes += 260 + quoted(mark.note ?? "");
    if (mark.track === undefined || mark.cue === undefined) continue;
    const found = subtitle(mark.track);
    bytes += (utf8(found?.label) + utf8(found?.file_name)) * 2;
    if (mark.suggest !== undefined) bytes += quoted(mark.suggest);
    const text = mark.cue_edit !== "add" ? cues[mark.track]?.find((cue) => cue.number === mark.cue)?.text : undefined;
    if (text !== undefined) bytes += quoted(text);
  }
  return bytes;
}

// MARK: The draft's cue marks

/** A mark while the owner makes it: its handle, when it was made, and whether it has a spoken note. */
export interface DraftMark {
  id: string;
  seq: number;
  mark: Wire.Mark;
  spoken?: boolean;
}

/**
 * Numbered across the message: by media in the order shown, then time, then
 * creation; a video's cue marks after its other marks, in the order made.
 */
export function renumbered<T extends DraftMark>(marks: T[], blobs: string[]): T[] {
  const order = (blob: string) => {
    const index = blobs.indexOf(blob);
    return index < 0 ? Infinity : index;
  };
  const frame = (mark: Wire.Mark) => mark.at_ms ?? mark.start_ms ?? 0;
  return [...marks]
    .sort((a, b) => {
      const [ia, ib] = [order(a.mark.blob), order(b.mark.blob)];
      if (ia !== ib) return ia - ib;
      const [ca, cb] = [isCueMark(a.mark), isCueMark(b.mark)];
      if (ca !== cb) return ca ? 1 : -1;
      if (!ca && frame(a.mark) !== frame(b.mark)) return frame(a.mark) - frame(b.mark);
      return a.seq - b.seq;
    })
    .map((entry, index) => ({ ...entry, mark: { ...entry.mark, number: index + 1 } }));
}

/** The change, remove, or note mark on one cue, if any. */
export function markOnCue<T extends DraftMark>(marks: T[], video: string, track: string, cue: number): T | undefined {
  return marks.find((entry) => entry.mark.blob === video && entry.mark.track === track && entry.mark.cue === cue && entry.mark.cue_edit !== "add");
}

/**
 * Sets what the owner did to a cue. Editing a mark (`editing`) replaces it,
 * keeping its spoken note; undefined clears it. A change, remove, or note
 * replaces the cue's own mark, one per cue; an add is a mark of its own.
 * Returns the marks, numbered, and the one set.
 */
export function withCue(
  marks: DraftMark[],
  blobs: string[],
  mark: Wire.Mark | undefined,
  options: { editing?: string; id?: () => string } = {},
): { marks: DraftMark[]; set?: DraftMark } {
  const existing =
    (options.editing ? marks.find((entry) => entry.id === options.editing) : undefined) ??
    (mark && mark.cue_edit !== "add" && mark.track !== undefined && mark.cue !== undefined ? markOnCue(marks, mark.blob, mark.track, mark.cue) : undefined);
  if (!mark) return { marks: renumbered(existing ? marks.filter((entry) => entry !== existing) : marks, blobs) };
  let set: DraftMark;
  let next: DraftMark[];
  if (existing) {
    set = { ...existing, mark };
    next = marks.map((entry) => (entry === existing ? set : entry));
  } else {
    set = { id: options.id?.() ?? crypto.randomUUID(), seq: Math.max(0, ...marks.map((entry) => entry.seq)) + 1, mark };
    next = [...marks, set];
  }
  const numbered = renumbered(next, blobs);
  return { marks: numbered, set: numbered.find((entry) => entry.id === set.id) };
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
}

/** Scalars per second of a cue; undefined when it has no length or text. */
function rate(cue: Cue): number | undefined {
  const duration = cue.endMs - cue.startMs;
  const count = scalars(cue.text);
  return duration > 0 && count > 0 ? count / (duration / 1000) : undefined;
}

/** For a changed cue: its rate applied to the new text. */
export function lengthHint(cue: Cue, text: string): LengthHint | undefined {
  const r = rate(cue);
  if (r === undefined) return undefined;
  const own = (cue.endMs - cue.startMs) / 1000;
  const estimate = scalars(text) / r;
  return { estimate, own, long: estimate > own * 1.2 + 0.3 + 1e-9 };
}

/** For an added cue: the track's median rate; never long. */
export function addedHint(text: string, cues: Cue[]): LengthHint | undefined {
  const rates = cues
    .map(rate)
    .filter((r): r is number => r !== undefined)
    .sort((a, b) => a - b);
  if (!rates.length) return undefined;
  const half = Math.floor(rates.length / 2);
  const median = rates.length % 2 === 1 ? rates[half] : (rates[half - 1] + rates[half]) / 2;
  return { estimate: scalars(text) / median, long: false };
}

/** "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue. */
export function hintText(hint: LengthHint): string {
  const estimate = `≈ ${hint.estimate.toFixed(1)} s`;
  return hint.own !== undefined ? `${estimate} / ${hint.own.toFixed(1)} s` : estimate;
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
  const role = roleWords(track?.role);
  const cue = mark.cue ?? 0;
  let heading: string;
  switch (mark.cue_edit) {
    case "change":
      heading = `Change ${role} cue ${cue}`;
      break;
    case "remove":
      heading = `Remove ${role} cue ${cue}`;
      break;
    case "add": {
      const at = mark.at_ms !== undefined ? `, at ${markTime(mark.at_ms)}` : "";
      heading = cue === 0 ? `New ${role} cue first${at}` : `New ${role} cue after ${cue}${at}`;
      break;
    }
    default:
      heading = `Note on ${role} cue ${cue}`;
  }
  return track ? `${heading} · ${trackTitle(track)}` : heading;
}

/** The cue's words now and the suggestion: "“now” → “then”"; a new cue's words; a removed or noted cue's words. */
export function cueWords(mark: Wire.Mark, current: string | undefined): string | undefined {
  const quote = (text: string) => `“${text}”`;
  const now = mark.cue_edit === "add" ? undefined : current;
  switch (mark.cue_edit) {
    case "change": {
      const words = [now, mark.suggest].filter((text): text is string => text !== undefined).map(quote);
      return words.length ? words.join(" → ") : undefined;
    }
    case "add":
      return mark.suggest !== undefined ? quote(mark.suggest) : undefined;
    default:
      return now !== undefined ? quote(now) : undefined;
  }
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
