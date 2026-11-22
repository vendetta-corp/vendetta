// The use-case films' beat grid: the short music bed (audio/build-bgm-short.sh), accepted in
// analysis/short/grid_drift.json. Every cut and big move of a film is a beat of this grid.
export const FPS = 30;
/** The analysed first beat of the bed, in seconds, and the beat's length (130 BPM). */
export const BEAT0 = -0.0033;
export const BEAT_INT = 0.46155287488626057;
export const beatT = (n: number) => BEAT0 + n * BEAT_INT;
export const beatF = (n: number) => Math.max(0, Math.round(beatT(n) * FPS));

/**
 * The bed, in beats (bars are four): drums come in over 0-16, the full mix runs 16-48, bar 48-52
 * is thinner, 52-64 is full again, and 64-80 is the track's own fade (64-68 still nearly full).
 * A film uses a prefix: its length is a whole number of bars, at most 80 beats.
 */
export const BED = { file: "promo/audio/bgm-short.wav", beats: 80, full: 16, thin: [48, 52], fade: 64 } as const;

export interface Span { from: number; to: number }
/** A text on screen, in beats of the film. */
export interface Text { text: string; beats: [number, number] }
/** A cue or a text of a shot, as frames inside that shot. */
export const local = (shotBeats: readonly [number, number], beat: number) => beatF(beat) - beatF(shotBeats[0]);
export const localSpan = (shotBeats: readonly [number, number], t: Text): Span => ({ from: local(shotBeats, t.beats[0]), to: local(shotBeats, t.beats[1]) });
export const shotFrames = (beats: readonly [number, number]) => beatF(beats[1]) - beatF(beats[0]);
