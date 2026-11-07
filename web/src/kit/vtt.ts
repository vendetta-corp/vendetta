// A video's subtitle tracks and the WebVTT subset Muxscope serves them as.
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
  return track.language ? `${track.label} · ${track.language.toUpperCase()}` : track.label;
}

/** A role as the agent's prompt words it. */
export function roleWords(role: Wire.SubtitleRole | undefined): string {
  return role === "narration" ? "narration" : role === "onscreen" ? "on-screen text" : "subtitle";
}

// Swift's `.whitespaces`: spaces (Zs) and tab, never a line break.
const edges = /^[\p{Zs}\t]+|[\p{Zs}\t]+$/gu;
const lineEdges = /^[\n\r\u0085\u2028\u2029\u000b\u000c]+|[\n\r\u0085\u2028\u2029\u000b\u000c]+$/g;

/** Spaces and tabs off both ends. */
export function trimSpaces(text: string): string {
  return text.replace(edges, "");
}

/** Line breaks off both ends. */
export function trimLines(text: string): string {
  return text.replace(lineEdges, "");
}

/** `[hh:]mm:ss.mmm` in milliseconds. */
function time(text: string): number | undefined {
  const pieces = trimSpaces(text)
    .split(":")
    .filter((piece) => piece !== "");
  if (pieces.length < 2 || pieces.length > 3) return undefined;
  const seconds = pieces[pieces.length - 1].split(".").filter((piece) => piece !== "");
  const int = (piece: string) => (/^[+-]?\d+$/.test(piece) ? Number(piece) : undefined);
  if (seconds.length !== 2 || seconds[1].length !== 3) return undefined;
  const [s, ms] = [int(seconds[0]), int(seconds[1])];
  const numbers = pieces.slice(0, -1).map(int);
  if (s === undefined || ms === undefined || numbers.some((n) => n === undefined)) return undefined;
  const hours = pieces.length === 3 ? numbers[0]! : 0;
  const minutes = numbers[numbers.length - 1]!;
  return ((hours * 60 + minutes) * 60 + s) * 1000 + ms;
}

/** Tags dropped, as Muxscope drops them from what it keeps. */
function untagged(text: string): string {
  return text.includes("<") ? text.replace(/<[^>]*>/g, "") : text;
}

function unescape(text: string): string {
  return text.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&nbsp;", " ").replaceAll("&amp;", "&");
}

/**
 * The normalized WebVTT Muxscope serves a track as: `WEBVTT`, a blank line,
 * then per cue its number, `hh:mm:ss.mmm --> hh:mm:ss.mmm`, and its text with
 * `&`, `<`, `>` escaped. Read leniently: ids, settings and other blocks are
 * skipped, and cues are numbered by their place. Not WebVTT is undefined.
 */
export function parseVtt(text: string): Cue[] | undefined {
  let body = text.replaceAll("\r\n", "\n").replaceAll("\r", "\n");
  if (body.startsWith("﻿")) body = body.slice(1);
  if (!body.startsWith("WEBVTT")) return undefined;
  const cues: Cue[] = [];
  for (const block of body.split("\n\n").slice(1)) {
    const lines = block.split("\n");
    while (lines.length && lines[0] === "") lines.shift();
    const timing = lines.findIndex((line) => line.includes("-->"));
    if (timing < 0) continue;
    const head = trimSpaces(lines[0]);
    if (head.startsWith("NOTE") || head.startsWith("STYLE") || head.startsWith("REGION")) continue;
    const parts = lines[timing].split("-->");
    if (parts.length !== 2) continue;
    const start = time(parts[0]);
    const end = time(trimSpaces(parts[1]).split(" ")[0] ?? "");
    if (start === undefined || end === undefined) continue;
    const words = trimLines(
      lines
        .slice(timing + 1)
        .map((line) => unescape(trimSpaces(untagged(line))))
        .join("\n"),
    );
    cues.push({ number: cues.length + 1, startMs: start, endMs: end, text: words });
  }
  return cues;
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
