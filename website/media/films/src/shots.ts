// The films as data: shots, items, captions. No React here, so render.ts reads it too.

export const FPS = 30;

/** Film seconds to clip seconds: straight lines between the given points, flat outside them. */
export type TimeMap = [number, number][];
export function mapTime(map: TimeMap, t: number): number {
  if (t <= map[0][0]) return map[0][1];
  for (let i = 1; i < map.length; i++) {
    const [t1, c1] = map[i];
    const [t0, c0] = map[i - 1];
    if (t <= t1) return t1 === t0 ? c1 : c0 + ((t - t0) / (t1 - t0)) * (c1 - c0);
  }
  return map[map.length - 1][1];
}

export type Kind = "phone" | "browser" | "terminal" | "bare";
/** Part of a capture, as fractions of it: x, y, width, height. */
export type Crop = [number, number, number, number];
export interface Item {
  slug: string;
  kind?: Kind;
  /** Where in the clip the shot starts, in seconds, and how fast it plays (0 holds the frame). */
  from?: number;
  rate?: number;
  /** Or an exact mapping of the shot's seconds to the clip's. */
  map?: TimeMap;
  crop?: Crop;
  /** Alone and larger than the stage, centred, its top or bottom past the edge; `focus` says which part stays (the hero's close look at the phone). */
  zoom?: number;
  /** A wide capture alone spans the frame and shows as much of its height as fits; `focus` says which part (0 top, 1 bottom). */
  focus?: number;
  /** A phone alone stands whole at the left with its caption beside it; `detail` is the part of its screen shown again, larger, under the caption. */
  detail?: Crop;
  /** Stands like a phone (whole, at the left) though it is not one. */
  side?: boolean;
  label?: string;
}
export interface Title {
  headline: string;
  lines?: string[];
  mono?: string;
}
export interface Shot {
  /** Seconds. */
  dur: number;
  caption?: string;
  /** Text the shot itself shows (a title card), for the text track only. */
  say?: string;
  items?: Item[];
  /** The same shot for the vertical cut, when it needs other captures. */
  vertical?: Item[];
  title?: Title;
  /** `desk`: the first capture large on the left, the second (a phone) flat at the right. `beside`: the first (a phone) whole at the left, the caption beside it and the second capture under the caption. Otherwise a row, or a column in a tall film. */
  layout?: "desk" | "beside";
  /** Where the camera starts: its scale (1 by default). The push goes on from there. */
  cam?: number;
  /** How far the slow push goes, as a fraction (0.02 by default), and toward where on the stage. */
  push?: number;
  origin?: [number, number];
}
export interface Film {
  id: string;
  width: number;
  height: number;
  shots: Shot[];
  alt: string;
  /** The poster's moment, in seconds, and the largest file the site takes. */
  posterAt: number;
  maxBytes: number;
  /** A loop: its last frames dissolve into its first. */
  loop?: boolean;
}

export const clipTime = (item: Item, t: number) => (item.map ? mapTime(item.map, t) : (item.from ?? 0) + t * (item.rate ?? 1));

/** When each caption shows: consecutive shots with one caption share it. */
export function captions(shots: Shot[]): { from: number; to: number; text: string }[] {
  const out: { from: number; to: number; text: string }[] = [];
  let at = 0;
  for (const shot of shots) {
    const last = out[out.length - 1];
    if ((shot.caption ?? shot.say) && last && last.text === (shot.caption ?? shot.say) && Math.abs(last.to - at) < 1e-6) last.to = at + shot.dur;
    else if (shot.caption ?? shot.say) out.push({ from: at, to: at + shot.dur, text: (shot.caption ?? shot.say)! });
    at += shot.dur;
  }
  return out;
}

export const filmSeconds = (shots: Shot[]) => shots.reduce((sum, shot) => sum + shot.dur, 0);

