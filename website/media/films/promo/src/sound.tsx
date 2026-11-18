// The music bed and the sound effects, on the film's timeline. Every sound is pinned to a
// shot's own cue (the frame of the action it belongs to), never to a bare frame number.
// The bed has its own switch, so the film without music keeps every sound.
import React from "react";
import { Audio, Sequence, interpolate, staticFile, useCurrentFrame } from "remotion";
import manifest from "../audio/sfx/audio-manifest.json";
import { FPS, SHOTS, TOTAL, beatF, type ShotName } from "./timeline";
import { OPEN_CUES } from "./shots/Open";
import { LEFT_CUES } from "./shots/Left";
import { ADDS_CUES } from "./shots/Adds";
import { HARNESS_CUES } from "./shots/Harness";
import { APPS_CUES } from "./shots/Apps";
import { OUTRO_CUES } from "./shots/Outro";

const CUES: Record<ShotName, Record<string, number>> = { open: OPEN_CUES, left: LEFT_CUES, adds: ADDS_CUES, harness: HARNESS_CUES, apps: APPS_CUES, outro: OUTRO_CUES };

/**
 * How far the rendered sound track trails the picture, in frames: measured on this pipeline
 * (see analysis/render/sync.json) and taken off every sound's start. The music's share of it
 * is OUTPUT_AUDIO_OFFSET_SEC in timeline.ts.
 */
export const OUTPUT_AUDIO_OFFSET_F = 0;

// Files by what they are (audio/sfx/audio-manifest.json holds source, author, licence, and measurements).
const F = {
  riser: "fs-859482.mp3", // a short subtle riser
  riserHit: "fs-757581.mp3", // a riser that ends in its own hit
  impact: "fs-671375.mp3", // a cinematic impact, peak at its head
  whooshA: "fs-719637.mp3", // bamboo through air
  whooshB: "fs-719636.mp3", // the same stick, another swing
  swish: "fs-877976.mp3", // a short bright swish
  cardDeal: "fs-571577.mp3", // a playing card dealt onto a table
  cardFlick: "fs-120508.mp3", // a card flicked
  tap: "fs-623624.mp3", // a finger on canvas
  softHit: "fs-653910.mp3", // a soft hit
  shimmer: "fs-858810.mp3", // a bright pad that swells
  buzz: "fs-476836.mp3", // a phone's short buzz
} as const;
type File = (typeof F)[keyof typeof F];
const measured = Object.fromEntries(manifest.assets.map((a) => [a.file, a.analysis])) as Record<string, { energy_peak_seconds: number; active_start_seconds: number; duration_seconds: number }>;
/** Where a file's sound sits inside it: its loudest 10 ms, or its first sound for swells and drops that are placed by their start. */
const lag = (file: File, by: "peak" | "start") => (by === "peak" ? measured[file].energy_peak_seconds : measured[file].active_start_seconds) * FPS;

interface Sfx { at: number; file: File; volume: number; by: "peak" | "start"; frames?: number; what: string }
const cue = (shot: ShotName, name: string, offset = 0) => {
  const local = CUES[shot][name];
  if (local === undefined) throw new Error(`no cue ${shot}.${name}`);
  return SHOTS[shot].from + local + offset;
};
const s = (shot: ShotName, name: string, file: File, volume: number, what: string, by: "peak" | "start" = "peak", offset = 0, frames?: number): Sfx => ({ at: cue(shot, name, offset), file, volume, by, frames, what });
const ladder = (i: number, n: number, from: number, to: number) => from + ((to - from) * i) / Math.max(1, n - 1);

const deals = [0, 1, 2, 3, 4, 5, 6, 7, 8];
const stops = [0, 1, 2, 3, 4, 5, 6];
export const SFX: Sfx[] = [
  // open: the letters wipe in; a rise under the breath that peaks as the plunge lands on beat 16.
  s("open", "wipe", F.swish, 0.22, "the headline wipes in"),
  s("open", "impact", F.riser, 0.34, "rise through the breath and the plunge"),
  s("open", "impact", F.impact, 0.4, "the plunge lands in the terminal"),
  // left: one swing per flight, the two takes alternating; a swish as the pan whips away.
  s("left", "flight1", F.whooshA, 0.85, "flight to the Claude Code pane", "peak", 8),
  s("left", "flight2", F.whooshB, 0.85, "flight to the omp pane", "peak", 8),
  s("left", "whip", F.swish, 0.8, "whip-pan out", "peak", 3),
  // adds: the phone brakes in and buzzes with the question; the punch on beat 48; the tap.
  s("adds", "questionArrives", F.buzz, 0.55, "the question reaches the phone"),
  s("adds", "punchStart", F.whooshA, 0.7, "the crash zoom leaves"),
  s("adds", "punch", F.impact, 0.42, "the crash zoom lands on the options"),
  s("adds", "tap", F.tap, 0.6, "Redis is tapped"),
  s("adds", "pullBack", F.whooshB, 0.85, "the pull back", "peak", 10),
  // harness: each card leaves with a flick and lands as a dealt card; quieter as they come faster.
  ...deals.flatMap((k) => [
    ...(k % 2 === 0 ? [s("harness", `deal${k}`, F.cardFlick, ladder(k, 9, 1, 0.7), `card ${k} leaves the stack`)] : []),
    s("harness", `land${k}`, F.cardDeal, ladder(k, 9, 1, 0.75), `card ${k} lands in its lane`),
    s("harness", `land${k}`, F.softHit, ladder(k, 9, 0.34, 0.2), `card ${k}'s weight`),
  ]),
  s("harness", "settle", F.softHit, 0.3, "the board settles"),
  // apps: a swing per slide, the takes alternating and thinning; a soft hit as each slab lifts.
  ...stops.flatMap((k) => [
    s("apps", `slide${k}`, k % 2 === 0 ? F.whooshA : F.whooshB, ladder(k, 7, 0.9, 0.75), `the rail moves to stop ${k}`, "peak", 5),
    s("apps", `land${k}`, F.softHit, ladder(k, 7, 0.8, 0.6), `slab ${k} lifts`),
  ]),
  // outro: a rise through the gather whose own hit is the mark landing on beat 116; a shimmer under the wordmark.
  s("outro", "markLand", F.riserHit, 0.55, "rise through the gather, the mark lands"),
  s("outro", "wordmarkIn", F.shimmer, 0.7, "the wordmark presses in", "start"),
];

/** Where each sound starts once its own lag and the output offset are taken off. */
export const SFX_PLACED = SFX.map((x) => ({ ...x, from: Math.max(0, Math.round(x.at - lag(x.file, x.by) - OUTPUT_AUDIO_OFFSET_F)) }));
/** Actions inside shots that are pinned to a beat, for the check after a render. */
export const BEAT_ACTIONS = [
  { what: "crash zoom lands", frame: cue("adds", "punch"), beat: 48 },
  { what: "first card leaves", frame: cue("harness", "deal0"), beat: 70 },
  { what: "last card lands", frame: cue("harness", "land8"), beat: 80 },
  { what: "mark lands", frame: cue("outro", "markLand"), beat: 116 },
  ...stops.slice(1).map((k) => ({ what: `apps stop ${k} lands`, frame: cue("apps", `land${k}`), beat: 84 + 4 * k })),
];

const BED_VOLUME = 0.44;

export const Sound: React.FC<{ bgm: boolean; sfx: boolean }> = ({ bgm, sfx }) => {
  const frame = useCurrentFrame();
  // The track is quiet before its full mix (beat 48): the pads play at twice the bed level, the first drums at one and a half.
  const fade = interpolate(frame, [0, 8, beatF(14), beatF(16), beatF(44), beatF(48), TOTAL - 60, TOTAL - 2], [0, 2, 2, 1.5, 1.5, 1, 1, 0], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  return (
    <>
      {bgm && <Audio src={staticFile("promo/audio/bgm.wav")} volume={BED_VOLUME * fade} />}
      {sfx &&
        SFX_PLACED.map((x, i) => {
          const from = x.from;
          const frames = x.frames ?? Math.ceil(measured[x.file].duration_seconds * FPS) + 2;
          return (
            <Sequence key={i} name={x.what} from={from} durationInFrames={Math.min(frames, TOTAL - from)}>
              <Audio src={staticFile(`promo/audio/sfx/${x.file}`)} volume={x.volume} />
            </Sequence>
          );
        })}
    </>
  );
};
