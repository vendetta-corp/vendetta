// The owner's marks on an agent's photos, videos, and audio files: drafts,
// their numbering across one reply, the pictures that show them, and every
// check Muxscope makes before it takes them (plugins/messaging/src/marks.rs).
import type { Blob, Message } from "./models";
import type * as Wire from "./wire";

// MARK: Places and times

/** A rectangle on a picture, 0 to 1 of it from its top left. */
export interface MarkRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** A highlighter stroke: `width` is a fraction of the picture's width. */
export interface MarkStroke {
  width: number;
  points: [number, number][];
}

/** Where on a picture a mark is. */
export type MarkRegion = { rect: MarkRect } | { stroke: MarkStroke };

/** When in a video or sound a mark is: one frame, or a segment. */
export type MarkTime = { at: number } | { start: number; end: number };

/** On a subtitle cue: which, and what the owner suggests. */
export interface CueMark {
  track: string;
  cue: number;
  edit?: Wire.CueEdit;
  suggest?: string;
}

/** A recording kept in this browser until its send is accepted. */
export interface VoiceClip {
  /** The local blob that holds it. */
  id: string;
  mime: string;
  size: number;
  /** Seconds. */
  duration?: number;
}

/** The owner's note on a place in a photo, video, or audio file, as the editor holds it. */
export interface DraftMark {
  /** The editor's own handle; never sent. */
  id: string;
  number: number;
  blob: string;
  note: string;
  time?: MarkTime;
  region?: MarkRegion;
  /** Order of creation, which breaks ties in numbering. */
  seq: number;
  /** The note spoken, recorded in this browser; never in what `send` takes for the mark. */
  voice?: VoiceClip;
  cue?: CueMark;
}

export const MAX_MARKS = 20;
export const MAX_NOTE = 1000;
export const MAX_POINTS = 64;
export const MAX_STROKE_WIDTH = 0.25;
export const MAX_PICTURES = 10;
/** Each marked picture, and all of them together. */
export const MAX_PICTURE_BYTES = 8 * 1024 * 1024;
export const MAX_PICTURES_BYTES = 16 * 1024 * 1024;
/** The marked pictures' long side. */
export const PICTURE_PIXELS = 2048;
/** Voice one send carries, all clips together, until Muxscope says its own. */
export const MAX_VOICE_SECONDS = 15 * 60;
export const MAX_VOICE_BYTES = 16 * 1024 * 1024;
export const MAX_CLIPS = 21;
/** A drawn highlight's width. */
export const STROKE_WIDTH = 0.035;
/** Muxscope's own slack on a rectangle's far edges. */
const EPSILON = 1e-6;

export const isImage = (blob: Pick<Blob, "mime">) => blob.mime.startsWith("image/");
export const isVideo = (blob: Pick<Blob, "mime">) => blob.mime.startsWith("video/");
/** An agent's audio file Muxscope keeps, not a voice note or spoken reply. */
export const isAudioFile = (blob: Pick<Blob, "mime" | "id">) => blob.mime.startsWith("audio/") && blob.id.startsWith("m-");
/** What marks can go on: a photo, a video, or an audio file. */
export const isMarkable = (blob: Pick<Blob, "mime" | "id">) => isImage(blob) || isVideo(blob) || isAudioFile(blob);
/** Listed but no longer kept by Muxscope. */
export const isGone = (blob: Pick<Blob, "size">) => blob.size === 0;

/** A note's length as Muxscope counts it: Unicode scalars, not characters. */
export function noteLength(note: string): number {
  let count = 0;
  for (const _ of note) count++;
  return count;
}

/** A note cut to what Muxscope takes, by scalars. */
export function fitted(note: string): string {
  if (noteLength(note) <= MAX_NOTE) return note;
  return [...note].slice(0, MAX_NOTE).join("");
}

/** As Muxscope refuses them: control characters (category Cc) but newline. Joiners and other format characters are fine. */
export function hasControl(note: string): boolean {
  for (const ch of note) {
    const code = ch.codePointAt(0)!;
    if (ch !== "\n" && (code <= 0x1f || (code >= 0x7f && code <= 0x9f))) return true;
  }
  return false;
}

const clamp01 = (value: number) => Math.min(Math.max(value, 0), 1);

/** Kept inside the picture and at least `minimum` a side. */
export function clampRect(rect: MarkRect, minimum = 0.01): MarkRect {
  const w = Math.min(Math.max(rect.w, minimum), 1);
  const h = Math.min(Math.max(rect.h, minimum), 1);
  return { x: Math.min(Math.max(rect.x, 0), 1 - w), y: Math.min(Math.max(rect.y, 0), 1 - h), w, h };
}

export function rectValid(rect: MarkRect): boolean {
  const finite = [rect.x, rect.y, rect.w, rect.h].every(Number.isFinite);
  return finite && rect.x >= 0 && rect.y >= 0 && rect.w > 0 && rect.h > 0 && rect.x + rect.w <= 1 + EPSILON && rect.y + rect.h <= 1 + EPSILON;
}

export function strokeValid(stroke: MarkStroke): boolean {
  return (
    Number.isFinite(stroke.width) &&
    stroke.width > 0 &&
    stroke.width <= MAX_STROKE_WIDTH &&
    stroke.points.length >= 2 &&
    stroke.points.length <= MAX_POINTS &&
    stroke.points.every((p) => p.length === 2 && p.every((v) => Number.isFinite(v) && v >= 0 && v <= 1))
  );
}

export function regionValid(region: MarkRegion): boolean {
  return "rect" in region ? rectValid(region.rect) : strokeValid(region.stroke);
}

/** A stroke's points' bounds, widened by half its width (in the picture's height units through `aspect`, width over height), within the picture. */
export function strokeBounds(stroke: MarkStroke, aspect = 1): MarkRect {
  const first = stroke.points[0];
  if (!first) return { x: 0, y: 0, w: 0, h: 0 };
  let [minX, minY] = first;
  let [maxX, maxY] = first;
  for (const [x, y] of stroke.points) {
    minX = Math.min(minX, x);
    minY = Math.min(minY, y);
    maxX = Math.max(maxX, x);
    maxY = Math.max(maxY, y);
  }
  const half = stroke.width / 2;
  const halfY = half * aspect;
  const x0 = Math.max(0, minX - half);
  const y0 = Math.max(0, minY - halfY);
  const x1 = Math.min(1, maxX + half);
  const y1 = Math.min(1, maxY + halfY);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

export function regionBounds(region: MarkRegion, aspect = 1): MarkRect {
  return "rect" in region ? region.rect : strokeBounds(region.stroke, aspect);
}

/** The frame a region on a time is drawn on. */
export function frameMs(time: MarkTime): number {
  return "at" in time ? time.at : time.start;
}

// MARK: Strokes

function distance(p: [number, number], a: [number, number], b: [number, number], aspect: number): number {
  // In picture-width units: y scaled by height over width.
  const [px, py, ax, ay, bx, by] = [p[0], p[1] / aspect, a[0], a[1] / aspect, b[0], b[1] / aspect];
  const [dx, dy] = [bx - ax, by - ay];
  const length = dx * dx + dy * dy;
  const t = length === 0 ? 0 : Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / length));
  const [cx, cy] = [ax + t * dx - px, ay + t * dy - py];
  return Math.sqrt(cx * cx + cy * cy);
}

function rdp(points: [number, number][], tolerance: number, aspect: number): [number, number][] {
  if (points.length <= 2) return points;
  const keep = points.map(() => false);
  keep[0] = true;
  keep[points.length - 1] = true;
  const stack: [number, number][] = [[0, points.length - 1]];
  while (stack.length) {
    const [start, end] = stack.pop()!;
    if (end <= start + 1) continue;
    let farthest = start;
    let far = 0;
    for (let index = start + 1; index < end; index++) {
      const d = distance(points[index], points[start], points[end], aspect);
      if (d > far) {
        far = d;
        farthest = index;
      }
    }
    if (far > tolerance) {
      keep[farthest] = true;
      stack.push([start, farthest], [farthest, end]);
    }
  }
  return points.filter((_, index) => keep[index]);
}

/** Ramer–Douglas–Peucker with a growing tolerance until at most `max` points remain, then even sampling. */
export function simplify(input: [number, number][], max = MAX_POINTS, aspect = 1): [number, number][] {
  const points: [number, number][] = [];
  for (const p of input) {
    const last = points.at(-1);
    if (!last || last[0] !== p[0] || last[1] !== p[1]) points.push(p);
  }
  if (points.length === 1) points.push(points[0]);
  if (points.length <= max) return points;
  let tolerance = 0.002;
  let result = points;
  for (let i = 0; i < 12; i++) {
    result = rdp(points, tolerance, aspect);
    if (result.length <= max) return result;
    tolerance *= 1.8;
  }
  const step = (result.length - 1) / (max - 1);
  return Array.from({ length: max }, (_, i) => result[Math.round(i * step)]);
}

/** As sent: points inside the picture, at most 64 of them, the width within bounds. */
export function simplified(stroke: MarkStroke, aspect = 1): MarkStroke {
  return {
    width: Math.min(Math.max(stroke.width, 0.001), MAX_STROKE_WIDTH),
    points: simplify(stroke.points.map(([x, y]) => [clamp01(x), clamp01(y)] as [number, number]), MAX_POINTS, aspect),
  };
}

// MARK: Reading

/** `0:03.2`, `1:02:03.5`: tenths are enough to read. */
export function markTime(ms: number): string {
  const tenths = Math.floor(Math.max(0, ms) / 100);
  const seconds = Math.floor(tenths / 10);
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const pad = (n: number) => String(n).padStart(2, "0");
  const base = h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
  return `${base}.${tenths % 10}`;
}

/** `0:42`: a length. */
export function markDuration(ms: number): string {
  const seconds = Math.round(Math.max(0, ms) / 1000);
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

/** How a mark reads in a list: its time, if any, and kind. */
export function markSummary(mark: Pick<DraftMark, "time" | "region">): string {
  const parts: string[] = [];
  if (mark.time) parts.push("at" in mark.time ? markTime(mark.time.at) : `${markTime(mark.time.start)}–${markTime(mark.time.end)}`);
  if (mark.region) parts.push("rect" in mark.region ? "Area" : "Highlight");
  else if (mark.time) parts.push("at" in mark.time ? "Frame" : "Segment");
  return parts.filter(Boolean).join(" · ");
}

// MARK: The wire

/** As `send` takes it: never the editor's handle or the recording. */
export function wireMark(mark: DraftMark): Wire.Mark {
  const wire: Wire.Mark = { number: mark.number, blob: mark.blob, note: mark.note };
  if (mark.time && "at" in mark.time) wire.at_ms = mark.time.at;
  else if (mark.time) {
    wire.start_ms = mark.time.start;
    wire.end_ms = mark.time.end;
  }
  if (mark.region && "rect" in mark.region) wire.rect = { ...mark.region.rect };
  else if (mark.region) wire.stroke = { width: mark.region.stroke.width, points: mark.region.stroke.points.map(([x, y]) => [x, y]) };
  if (mark.cue) {
    wire.track = mark.cue.track;
    wire.cue = mark.cue.cue;
    if (mark.cue.edit) wire.cue_edit = mark.cue.edit;
    if (mark.cue.suggest !== undefined) wire.suggest = mark.cue.suggest;
  }
  return wire;
}

/** A sent mark, as a message carries it. */
export function fromWireMark(wire: Wire.Mark): DraftMark {
  const time: MarkTime | undefined =
    wire.at_ms !== undefined ? { at: wire.at_ms } : wire.start_ms !== undefined && wire.end_ms !== undefined ? { start: wire.start_ms, end: wire.end_ms } : undefined;
  const region: MarkRegion | undefined = wire.rect
    ? { rect: { ...wire.rect } }
    : wire.stroke
      ? { stroke: { width: wire.stroke.width, points: wire.stroke.points.filter((p) => p.length === 2).map(([x, y]) => [x, y] as [number, number]) } }
      : undefined;
  const cue: CueMark | undefined =
    wire.track !== undefined && wire.cue !== undefined ? { track: wire.track, cue: wire.cue, ...(wire.cue_edit ? { edit: wire.cue_edit } : {}), ...(wire.suggest !== undefined ? { suggest: wire.suggest } : {}) } : undefined;
  return {
    id: `mark-${wire.number}`,
    number: wire.number,
    blob: wire.blob,
    note: wire.note ?? "",
    seq: wire.number,
    ...(time ? { time } : {}),
    ...(region ? { region } : {}),
    ...(cue ? { cue } : {}),
  };
}

// MARK: Drafts

/** The owner's unsent marks on one reply's media, kept when the editor closes. */
export interface MarkDraft {
  /** The reply's first message (see `markGroups`): the draft's key. */
  group: string;
  topic?: string;
  /** The reply's photos, videos, and audio files, in the order shown. */
  blobs: string[];
  /** The audio files among `blobs`: their marks are times, never on a picture. */
  audio: string[];
  marks: DraftMark[];
  text: string;
  /** The reply spoken instead of written. */
  replyVoice?: VoiceClip;
  nextSeq: number;
}

export function newDraft(group: string, topic: string | undefined, blobs: string[], audio: string[] = []): MarkDraft {
  return { group, topic, blobs, audio, marks: [], text: "", nextSeq: 1 };
}

/** Marks already numbered, as a sent message carries them. */
export function numberedDraft(marks: DraftMark[], audio: string[] = []): MarkDraft {
  const sorted = marks.slice().sort((a, b) => a.number - b.number);
  return { group: "", blobs: [], audio, marks: sorted, text: "", nextSeq: Math.max(0, ...sorted.map((m) => m.seq)) + 1 };
}

export function isEmptyDraft(draft: MarkDraft): boolean {
  return !draft.marks.length && !draft.text && !draft.replyVoice;
}

/**
 * Numbered across the reply: by media in the order shown, then time, then
 * creation; a video's cue marks after its other marks, as made.
 */
export function renumber(draft: MarkDraft): MarkDraft {
  const order = new Map<string, number>();
  draft.blobs.forEach((id, index) => order.has(id) || order.set(id, index));
  const marks = draft.marks.slice().sort((a, b) => {
    const [ia, ib] = [order.get(a.blob) ?? Infinity, order.get(b.blob) ?? Infinity];
    if (ia !== ib) return ia < ib ? -1 : 1;
    if (!a.cue !== !b.cue) return a.cue ? 1 : -1;
    if (a.cue) return a.seq - b.seq;
    const [ta, tb] = [a.time ? frameMs(a.time) : 0, b.time ? frameMs(b.time) : 0];
    if (ta !== tb) return ta - tb;
    return a.seq - b.seq;
  });
  return { ...draft, marks: marks.map((m, index) => (m.number === index + 1 ? m : { ...m, number: index + 1 })) };
}

let handles = 0;
/** A fresh handle for a mark being made. */
export function markId(): string {
  handles += 1;
  return `m${Date.now().toString(36)}-${handles}`;
}

/** Adds a mark; returns the draft and the mark, numbered. */
export function addMark(draft: MarkDraft, mark: Omit<DraftMark, "id" | "number" | "seq"> & { id?: string }): [MarkDraft, DraftMark] {
  const made: DraftMark = { ...mark, note: mark.note ?? "", id: mark.id ?? markId(), number: 0, seq: draft.nextSeq };
  const next = renumber({ ...draft, nextSeq: draft.nextSeq + 1, marks: [...draft.marks, made] });
  return [next, next.marks.find((m) => m.id === made.id)!];
}

/** Changes a mark, keeping its place in the order it was made. */
export function updateMark(draft: MarkDraft, mark: DraftMark): MarkDraft {
  const index = draft.marks.findIndex((m) => m.id === mark.id);
  if (index < 0) return draft;
  const marks = draft.marks.slice();
  marks[index] = { ...mark, seq: marks[index].seq };
  return renumber({ ...draft, marks });
}

export function removeMark(draft: MarkDraft, id: string): MarkDraft {
  return renumber({ ...draft, marks: draft.marks.filter((m) => m.id !== id) });
}

export function findMark(draft: MarkDraft, id: string | undefined): DraftMark | undefined {
  return id === undefined ? undefined : draft.marks.find((m) => m.id === id);
}

export function marksOn(draft: MarkDraft, blob: string): DraftMark[] {
  return draft.marks.filter((m) => m.blob === blob);
}

/** The change, remove, or note mark on one cue, if any. */
export function cueMark(draft: MarkDraft, video: string, track: string, cue: number): DraftMark | undefined {
  return draft.marks.find((m) => m.blob === video && m.cue?.track === track && m.cue?.cue === cue && m.cue?.edit !== "add");
}

/**
 * Sets what the owner did to a cue. Editing a mark (`editing`) replaces it,
 * keeping its spoken note; undefined clears it. A change, remove, or note
 * replaces the cue's own mark, one per cue; an add is a mark of its own.
 */
export function setCue(draft: MarkDraft, mark: Omit<DraftMark, "id" | "number" | "seq"> | undefined, editing?: string): [MarkDraft, DraftMark | undefined] {
  const existing =
    findMark(draft, editing) ?? (mark?.cue && mark.cue.edit !== "add" ? cueMark(draft, mark.blob, mark.cue.track, mark.cue.cue) : undefined);
  if (!mark) return [existing ? removeMark(draft, existing.id) : draft, undefined];
  if (!existing) return addMark(draft, mark);
  const next = updateMark(draft, { ...mark, id: existing.id, number: existing.number, seq: existing.seq, voice: mark.voice ?? existing.voice });
  return [next, findMark(next, existing.id)];
}

/** Every recording the draft holds: the marks' notes, then the reply. */
export function draftClips(draft: MarkDraft): VoiceClip[] {
  return [...draft.marks.flatMap((m) => (m.voice ? [m.voice] : [])), ...(draft.replyVoice ? [draft.replyVoice] : [])];
}

/** The seconds a new recording may take, the send's clips sharing `maxSeconds`; `replacing` is the clip whose time is free again. */
export function voiceSecondsLeft(draft: MarkDraft, maxSeconds: number, replacing?: VoiceClip): number {
  const used = draftClips(draft)
    .filter((c) => c.id !== replacing?.id)
    .reduce((sum, c) => sum + (c.duration ?? 0), 0);
  return Math.max(0, maxSeconds - used);
}

/** Why its recordings can't go together, else undefined. */
export function voiceProblem(draft: MarkDraft, maxSeconds = MAX_VOICE_SECONDS): string | undefined {
  const clips = draftClips(draft);
  if (clips.length > MAX_CLIPS) return `At most ${MAX_CLIPS} recordings in one send.`;
  const seconds = clips.reduce((sum, c) => sum + (c.duration ?? 0), 0);
  if (seconds > maxSeconds) {
    return `The recordings come to ${markDuration(seconds * 1000)}; one send takes at most ${markDuration(maxSeconds * 1000)}. Shorten or delete some.`;
  }
  if (clips.reduce((sum, c) => sum + c.size, 0) > MAX_VOICE_BYTES) return "The recordings are larger than one send takes. Shorten or delete some.";
  return undefined;
}

/** One picture sent with marks: a photo, or one video frame, and the numbers it shows. */
export interface MarkPicture {
  blob: string;
  /** The frame, for a video. */
  timeMs?: number;
  numbers: number[];
}

/**
 * The pictures to send: one per photo with marks, and one per video frame
 * with a region or a frame mark. A segment without a region joins its first
 * frame's picture when there is one. Cue and audio marks have none.
 */
export function markPictures(draft: Pick<MarkDraft, "marks" | "audio">): MarkPicture[] {
  const audio = new Set(draft.audio);
  const marks = draft.marks.filter((m) => !m.cue && !audio.has(m.blob));
  const key = (mark: DraftMark) => (mark.time ? frameMs(mark.time) : undefined);
  const pictures: MarkPicture[] = [];
  for (const mark of marks) {
    const wantsOwn = !!mark.region || (!!mark.time && "at" in mark.time);
    const found = pictures.find((p) => p.blob === mark.blob && p.timeMs === key(mark));
    if (found) found.numbers.push(mark.number);
    else if (wantsOwn) pictures.push({ blob: mark.blob, ...(key(mark) !== undefined ? { timeMs: key(mark) } : {}), numbers: [mark.number] });
  }
  // A segment counted before its frame's picture appeared.
  for (const mark of marks) {
    if (mark.region || !mark.time || "at" in mark.time) continue;
    const found = pictures.find((p) => p.blob === mark.blob && p.timeMs === key(mark));
    if (found && !found.numbers.includes(mark.number)) {
      found.numbers.push(mark.number);
      found.numbers.sort((a, b) => a - b);
    }
  }
  // Over the bound, frame marks without a region go without a picture first.
  while (pictures.length > MAX_PICTURES) {
    let index = -1;
    for (let i = pictures.length - 1; i >= 0; i--) {
      if (marks.filter((m) => pictures[i].numbers.includes(m.number)).every((m) => !m.region)) {
        index = i;
        break;
      }
    }
    if (index < 0) break;
    pictures.splice(index, 1);
  }
  return pictures;
}

/**
 * The subtitle checks, which the cue editor provides: one cue mark against
 * its track, and all of a send's cue marks together (one per cue, the typed
 * block's 48 KiB). Without them a cue mark is taken as it is.
 */
export interface CueChecks {
  mark(mark: DraftMark, cue: CueMark, blob: Blob): string | undefined;
  all(marks: DraftMark[], media: Blob[]): string | undefined;
}

let registeredCueChecks: CueChecks | undefined;
export function setCueChecks(checks: CueChecks | undefined) {
  registeredCueChecks = checks;
}

/** Why the marks can't be sent as they are, else undefined. `media` are the reply's blobs. */
export function draftProblem(draft: MarkDraft, media: Blob[], cues: CueChecks | undefined = registeredCueChecks): string | undefined {
  if (!draft.marks.length) return "Add a mark first.";
  if (draft.marks.length > MAX_MARKS) return `At most ${MAX_MARKS} marks.`;
  for (const mark of draft.marks) {
    const blob = media.find((b) => b.id === mark.blob);
    const n = mark.number;
    if (!blob) return `Mark ${n} is on media that is gone.`;
    if (noteLength(mark.note) > MAX_NOTE) return `Mark ${n}'s note is longer than ${MAX_NOTE} characters.`;
    if (hasControl(mark.note)) return `Mark ${n}'s note has a control character.`;
    if (mark.region && !regionValid(mark.region)) return `Mark ${n} is outside the picture.`;
    if (mark.cue) {
      const problem = cues?.mark(mark, mark.cue, blob);
      if (problem) return problem;
      continue;
    }
    if (isVideo(blob) || isAudioFile(blob)) {
      if (isAudioFile(blob) && mark.region) return `Mark ${n}: an audio mark is a time or a segment.`;
      if (!mark.time) return `Mark ${n} needs a time.`;
      // Muxscope measures each video and sound; one it gave no length takes no time.
      const duration = blob.durationMs ?? 0;
      if ("at" in mark.time) {
        if (mark.time.at < 0 || mark.time.at > duration) return `Mark ${n} is past the video's end.`;
      } else if (mark.time.start < 0 || mark.time.end > duration || mark.time.start >= mark.time.end) {
        return `Mark ${n}'s segment must end after it starts.`;
      }
    } else {
      if (mark.time) return `Mark ${n} can't have a time on a photo.`;
      if (!mark.region) return `Mark ${n} needs a place on the photo.`;
    }
  }
  if (markPictures(draft).length > MAX_PICTURES) return `At most ${MAX_PICTURES} marked pictures: mark fewer frames.`;
  return cues?.all(draft.marks, media);
}

// MARK: Sends kept until accepted

/** A marked send as it went, kept in this browser with its pictures and recordings until the agent accepts it. */
export interface MarkSend {
  /** The draft it came from, dropped once accepted. */
  draft?: string;
  topic?: string;
  replyTo: string;
  text: string;
  /** As sent, each with its recording, if spoken. */
  marks: DraftMark[];
  marked: Wire.BlobRef[];
  replyVoice?: VoiceClip;
  /** The pictures' local blobs, each with the numbers it shows. */
  pictures: { id: string; mime: string; numbers: number[] }[];
}

/** The recordings, each with the mark it speaks for, the reply's last. */
export function sendVoices(send: Pick<MarkSend, "marks" | "replyVoice">): { clip: VoiceClip; mark?: number }[] {
  return [...send.marks.flatMap((m) => (m.voice ? [{ clip: m.voice, mark: m.number }] : [])), ...(send.replyVoice ? [{ clip: send.replyVoice }] : [])];
}

/** The words sent: none when the reply is spoken. */
export function sentText(send: Pick<MarkSend, "text" | "replyVoice">): string {
  return send.replyVoice ? "" : send.text.trim();
}

// MARK: Frames

/** Where frames can be marked: an exact frame at the very end usually can't be read, so times stop one frame before it. */
export const VideoFrames = {
  last(duration: number, durationMs: number | undefined, fps: number): number {
    const known = [duration > 0 ? duration : undefined, durationMs !== undefined ? durationMs / 1000 : undefined].filter((v): v is number => v !== undefined);
    if (!known.length) return 0;
    return Math.max(0, Math.min(...known) - 0.5 / Math.max(fps, 1));
  },
  /** Halfway through frame `index`, clear of rounding at its edges. */
  middle(index: number, fps: number): number {
    return (index + 0.5) / Math.max(fps, 1);
  },
  /** The frame showing at `seconds`. */
  index(seconds: number, fps: number): number {
    return Math.floor(Math.max(0, seconds) * Math.max(fps, 1) + 1e-6);
  },
  clamp(time: number, duration: number, durationMs: number | undefined, fps: number): number {
    return Math.min(Math.max(0, time), VideoFrames.last(duration, durationMs, fps));
  },
  /** Where a video paused while playing stands: the frame showing, within the frames that can be marked. */
  paused(seconds: number, duration: number, durationMs: number | undefined, fps: number): number {
    return VideoFrames.clamp(VideoFrames.middle(VideoFrames.index(seconds, fps), fps), duration, durationMs, fps);
  },
  /** Where Play starts: where the owner stands, or from the start once on the last frame. */
  playStart(time: number, duration: number, durationMs: number | undefined, fps: number): number {
    const end = VideoFrames.last(duration, durationMs, fps);
    if (end <= 0) return Math.max(0, time);
    return time >= end - 0.5 / Math.max(fps, 1) ? 0 : Math.max(0, time);
  },
};

// MARK: One reply's media

/**
 * Each message's group, by message ID. A live reply comes as its text
 * message, then its photos, videos, and audio files as messages of their
 * own: those, media alone from the same sender right after it, join it (an
 * audio message's text is its link's label). Anything else starts the next
 * group: a message with text (progress, another reply), another sender, or a
 * history copy, which holds its own media.
 */
export function markGroups(messages: readonly Message[]): Map<string, string> {
  const groups = new Map<string, string>();
  let group: string | undefined;
  let sender: Message["from"] | undefined;
  let open = false;
  for (const message of messages) {
    const mediaAlone =
      !message.history &&
      message.blobs.some(isMarkable) &&
      (message.kind === "audio" || ((message.kind === "image" || message.kind === "video" || message.kind === "album") && !message.text.trim()));
    if (group === undefined || !open || !mediaAlone || message.from !== sender) {
      group = message.id;
      sender = message.from;
    }
    groups.set(message.id, group);
    // A history copy holds its reply whole: nothing after joins it.
    open = !message.history;
  }
  return groups;
}

/** A photo, video, or audio file in a chat, with the message it came in and its reply's group. */
export interface MediaItem {
  blob: Blob;
  message: string;
  topic?: string;
  group: string;
}

/** Every photo, video, and audio file of `messages`, oldest first, each once. */
export function mediaItems(messages: readonly Message[]): MediaItem[] {
  const groups = markGroups(messages);
  const seen = new Set<string>();
  const items: MediaItem[] = [];
  for (const message of messages) {
    const group = groups.get(message.id) ?? message.id;
    for (const blob of message.blobs) {
      if (!isMarkable(blob) || seen.has(blob.id)) continue;
      seen.add(blob.id);
      items.push({ blob, message: message.id, topic: message.topic, group });
    }
  }
  return items;
}

/** Whether an item's message is one Muxscope has: an owner's message still sending can't be marked. */
export function canMark(item: MediaItem): boolean {
  return !!item.message && !item.message.startsWith("local-") && !isGone(item.blob);
}
