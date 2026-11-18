// The promo's one timeline: the beat grid of its music bed, the shots on that grid, and
// every on-screen text. Cuts, captions, sounds, and the .srt all read from here.

export const FPS = 30;
export const W = 1920;
export const H = 1080;

// The bed's grid (analysis/bed/grid_drift.json, "acceptance"): a beat every BEAT_INT seconds.
// SOURCE_BEAT0 is the analysed value and never absorbs render offsets; those go in OUTPUT_AUDIO_OFFSET_SEC.
export const SOURCE_BEAT0 = -0.002;
export const BEAT_INT = 0.46155287488626057;
export const OUTPUT_AUDIO_OFFSET_SEC = 0;
export const beatT = (n: number) => SOURCE_BEAT0 + OUTPUT_AUDIO_OFFSET_SEC + n * BEAT_INT;
export const beatF = (n: number) => Math.max(0, Math.round(beatT(n) * FPS));

export interface Span { from: number; to: number }
const span = (a: number, b: number): Span => ({ from: beatF(a), to: beatF(b) });

/** Shots, in beats of the bed. Bars are four beats; the drums enter at beat 8 and the full mix at 24. */
export const SHOT_BEATS = {
  open: [0, 8],
  left: [8, 24],
  adds: [24, 36],
  harness: [36, 56],
  apps: [56, 76],
  outro: [76, 94],
} as const;
export type ShotName = keyof typeof SHOT_BEATS;
export const SHOTS = Object.fromEntries(Object.entries(SHOT_BEATS).map(([k, [a, b]]) => [k, span(a, b)])) as Record<ShotName, Span>;
export const TOTAL = SHOTS.outro.to;
export const dur = (name: ShotName) => SHOTS[name].to - SHOTS[name].from;
/** A beat of the film as a frame inside a shot. */
export const localBeat = (name: ShotName, n: number) => beatF(n) - SHOTS[name].from;

/** Every text the film shows, in beats: the shots draw them, render.ts writes the .srt from them. */
export const TEXT = {
  headline: { beats: [0.3, 6.6], text: "Remote control for the agents on your computer" },
  // The four selling points (plan/positioning.md), in their order.
  left: { beats: [9, 15.6], text: "Your agents are where you left them" },
  terminal: { beats: [16, 23.6], text: "On your computer, in the terminal you started them in" },
  adds: { beats: [24.5, 27.8], text: "Vendetta adds to your workflow. Nothing is wrapped or replaced." },
  answer: { beats: [28.2, 35.6], text: "The question it asked is on your phone. Answer it there." },
  oneHarness: { beats: [36.5, 40.8], text: "It doesn't depend on one harness" },
  harness: { beats: [41.5, 56], text: "Claude Code, Codex, omp, OpenCode, Gemini CLI and Aider, side by side" },
  apps: { beats: [56.25, 76], text: "The apps go far beyond chatting and approving" },
  voice: { beats: [56, 58.8], text: "Voice notes" },
  listen: { beats: [59, 61.8], text: "Listen" },
  marks: { beats: [62, 64.8], text: "Marks on a video frame" },
  diffs: { beats: [65, 67.8], text: "Diffs" },
  pages: { beats: [68, 70.8], text: "Pages" },
  schedules: { beats: [71, 73.8], text: "Schedules" },
  timers: { beats: [74, 76], text: "Timers" },
  wordmark: { beats: [81, 94], text: "Vendetta" },
  open: { beats: [83, 94], text: "Free and open source. Runs on your computer." },
  url: { beats: [85, 94], text: "vendetta.sh" },
} as const;
export type TextName = keyof typeof TEXT;
/** A text's window as frames inside a shot. */
export const textSpan = (shot: ShotName, name: TextName): Span => ({ from: localBeat(shot, TEXT[name].beats[0]), to: localBeat(shot, TEXT[name].beats[1]) });
