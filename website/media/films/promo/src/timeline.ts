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
  hero: [16, 32],
  phone: [32, 48],
  screens: [48, 64],
  trio: [64, 88],
  deal: [88, 112],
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
  sorted: { beats: [17, 23], text: "Every agent, sorted by what it needs" },
  waiting: { beats: [24.5, 31], text: "This one has a question" },
  buttons: { beats: [33, 40], text: "The question reaches your phone as buttons" },
  answer: { beats: [41, 47.5], text: "Answer from wherever you are" },
  one: { beats: [50, 63.5], text: "One conversation on terminal, browser and phone" },
  voice: { beats: [65, 71.5], text: "Say it in a voice note" },
  marks: { beats: [73, 79.5], text: "Draw a box on the frame that's off" },
  working: { beats: [81, 87.5], text: "See the step it's on" },
  lead: { beats: [96, 111], text: "Agents that lead agents" },
  wordmark: { beats: [117, 138], text: "Vendetta" },
  open: { beats: [121, 138], text: "Free and open source. Runs on your computer." },
  url: { beats: [124, 138], text: "vendetta.sh" },
} as const;
export type TextName = keyof typeof TEXT;
/** A text's window as frames inside a shot. */
export const textSpan = (shot: ShotName, name: TextName): Span => ({ from: localBeat(shot, TEXT[name].beats[0]), to: localBeat(shot, TEXT[name].beats[1]) });
