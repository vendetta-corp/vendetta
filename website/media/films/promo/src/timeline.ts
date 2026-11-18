// The promo's one timeline: the beat grid of its music bed, the shots on that grid, and
// every on-screen text. Cuts, captions, sounds, and the .srt all read from here.

export const FPS = 30;
export const W = 1920;
export const H = 1080;

// The bed's grid (analysis/bed/grid_drift.json, "acceptance"): a beat every BEAT_INT seconds.
// SOURCE_BEAT0 is the analysed value and never absorbs render offsets; those go in OUTPUT_AUDIO_OFFSET_SEC.
export const SOURCE_BEAT0 = -0.0033;
export const BEAT_INT = 0.46155287488626057;
export const OUTPUT_AUDIO_OFFSET_SEC = 0;
export const beatT = (n: number) => SOURCE_BEAT0 + OUTPUT_AUDIO_OFFSET_SEC + n * BEAT_INT;
export const beatF = (n: number) => Math.max(0, Math.round(beatT(n) * FPS));

export interface Span { from: number; to: number }
const span = (a: number, b: number): Span => ({ from: beatF(a), to: beatF(b) });

/** Shots, in beats of the bed. Bars are four beats; the drums enter at beat 16 and the full mix at 48. */
export const SHOT_BEATS = {
  open: [0, 16],
  left: [16, 36],
  adds: [36, 60],
  harness: [60, 84],
  apps: [84, 112],
  outro: [112, 138],
} as const;
export type ShotName = keyof typeof SHOT_BEATS;
export const SHOTS = Object.fromEntries(Object.entries(SHOT_BEATS).map(([k, [a, b]]) => [k, span(a, b)])) as Record<ShotName, Span>;
export const TOTAL = SHOTS.outro.to;
export const dur = (name: ShotName) => SHOTS[name].to - SHOTS[name].from;
/** A beat of the film as a frame inside a shot. */
export const localBeat = (name: ShotName, n: number) => beatF(n) - SHOTS[name].from;

/** Every text the film shows, in beats: the shots draw them, render.ts writes the .srt from them. */
export const TEXT = {
  headline: { beats: [1.5, 15], text: "Remote control for the agents on your computer" },
  // The four selling points (plan/positioning.md), in their order.
  left: { beats: [18, 26.5], text: "Your agents are where you left them" },
  terminal: { beats: [27.5, 35.5], text: "On your computer, in the terminal you started them in" },
  adds: { beats: [37, 46.5], text: "Vendetta adds to your workflow. Nothing is wrapped or replaced." },
  answer: { beats: [49, 59.5], text: "The question it asked is on your phone. Answer it there." },
  harness: { beats: [70, 83.5], text: "Claude Code, Codex, omp, OpenCode, Gemini CLI and Aider, side by side" },
  apps: { beats: [85, 111.5], text: "The apps go far beyond chatting and approving" },
  voice: { beats: [84.5, 87.75], text: "Voice notes" },
  listen: { beats: [88.5, 91.75], text: "Listen" },
  marks: { beats: [92.5, 95.75], text: "Marks on a video frame" },
  diffs: { beats: [96.5, 99.75], text: "Diffs" },
  pages: { beats: [100.5, 103.75], text: "Pages" },
  schedules: { beats: [104.5, 107.75], text: "Schedules" },
  timers: { beats: [108.5, 111.75], text: "Timers" },
  wordmark: { beats: [117, 138], text: "Vendetta" },
  open: { beats: [121, 138], text: "Free and open source. Runs on your computer." },
  url: { beats: [124, 138], text: "vendetta.sh" },
} as const;
export type TextName = keyof typeof TEXT;
/** A text's window as frames inside a shot. */
export const textSpan = (shot: ShotName, name: TextName): Span => ({ from: localBeat(shot, TEXT[name].beats[0]), to: localBeat(shot, TEXT[name].beats[1]) });
