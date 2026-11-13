// A video's subtitle tracks and the WebVTT subset Muxscope serves them as.
import * as kit from "./rust";
import type * as Wire from "./wire";

/** One timed line of a track, numbered by its place in the file from 1. */
export interface Cue {
  number: number;
  startMs: number;
  endMs: number;
  text: string;
}

/** A video's tracks still kept, with cues to show, each once: a track is named by its content. */
export function tracks(video: { subtitles?: Wire.Subtitle[] } | undefined): Wire.Subtitle[] {
  const seen = new Set<string>();
  return (video?.subtitles ?? []).filter((track) => track.cues > 0 && !seen.has(track.id) && !!seen.add(track.id));
}

/** Its name in a switch: the label, with the language when there is one ("Narration · BG"). */
export function trackTitle(track: Wire.Subtitle): string {
  return kit.subtitleTrackTitle(track.label, track.language ?? undefined);
}

/** A role as the agent's prompt words it. */
export function roleWords(role: Wire.SubtitleRole | undefined): string {
  return kit.subtitleRoleWords(role);
}

/**
 * The normalized WebVTT Muxscope serves a track as: `WEBVTT`, a blank line,
 * then per cue its number, `hh:mm:ss.mmm --> hh:mm:ss.mmm`, and its text with
 * `&`, `<`, `>` escaped. Read leniently: ids, settings and other blocks are
 * skipped, and cues are numbered by their place. Not WebVTT is undefined.
 */
export function parseVtt(text: string): Cue[] | undefined {
  const cues = kit.subtitleParse(text);
  return cues === undefined ? undefined : (JSON.parse(cues) as Cue[]);
}

/** The cues showing at `ms`, in order. */
export function showing(cues: Cue[], ms: number): Cue[] {
  return cues.filter((cue) => cue.startMs <= ms && ms < cue.endMs);
}

/** The last cue starting at or before `ms`: what an added cue at the play head follows (0 for none). */
export function before(cues: Cue[], ms: number): number {
  for (let i = cues.length - 1; i >= 0; i--) if (cues[i].startMs <= ms) return cues[i].number;
  return 0;
}

/** What shows at `ms`: the cues there, a line each, or nothing. */
export function captionText(cues: Cue[] | undefined, ms: number): string | undefined {
  const lines = cues ? showing(cues, ms) : [];
  return lines.length ? lines.map((cue) => cue.text).join("\n") : undefined;
}
