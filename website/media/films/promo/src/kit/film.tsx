// A film: shots from the kit on the beat grid, with the music bed and the sounds over them.
// A film file exports one FilmDef; films/index.ts lists them; Root.tsx registers each as
// `<slug>` (1920 x 1080) and `<slug>-vertical` (1080 x 1920); render.ts renders them.
import React from "react";
import { AbsoluteFill, Audio, Sequence, interpolate, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import manifest from "../../audio/sfx/audio-manifest.json";
import { C, Tone } from "../lib/look";
import { forFrame, type CapName } from "./captures";
import { BED, FPS, beatF, shotFrames, type Text } from "./grid";
import { Fly, flyCues, flyTexts, titleAsFly, type FlySpec, type TitleSpec } from "./Fly";
import { Punch, punchCues, punchTexts, type PunchSpec } from "./Punch";
import { Rail, railCues, railTexts, type RailSpec } from "./Rail";
import { EndCard, endCues, endTexts, type EndSpec } from "./EndCard";

export type Shot = TitleSpec | FlySpec | PunchSpec | RailSpec | EndSpec;

// The promo's effects (audio/sfx/audio-manifest.json holds source, author, licence, and measurements).
export const SFX_FILES = {
  riser: "fs-859482.mp3", // a short subtle riser
  riserHit: "fs-757581.mp3", // a riser that ends in its own hit
  impact: "fs-671375.mp3", // a cinematic impact, peak at its head
  whooshA: "fs-719637.mp3", // bamboo through air
  whooshB: "fs-719636.mp3", // the same stick, another swing
  swish: "fs-877976.mp3", // a short bright swish
  tap: "fs-623624.mp3", // a finger on canvas
  softHit: "fs-653910.mp3", // a soft hit
  shimmer: "fs-858810.mp3", // a bright pad that swells
  buzz: "fs-476836.mp3", // a phone's short buzz
} as const;
export type SfxName = keyof typeof SFX_FILES;
/** A sound of the film's own, pinned to a cue of one of its shots. */
export interface FilmSfx { shot: number; cue: string; sound: SfxName; volume: number; what: string; by?: "peak" | "start"; offset?: number }

export interface FilmDef {
  slug: string;
  /** For the manifest: what the film shows, one sentence. */
  alt: string;
  /** The colour of the page it stands on (site/src/lib/looks.ts), which lights its stage. */
  tone: string;
  /** The beat whose frame is the poster. */
  poster: number;
  /** One after another, each starting on the beat the one before ends on. */
  shots: Shot[];
  /** Sounds beyond the ones each shot brings (a buzz when a card arrives, a tick when a state changes). */
  sfx?: FilmSfx[];
}

const asFly = (s: Shot) => (s.kind === "title" ? titleAsFly(s) : s);
/** A shot's cue frames, inside the shot. */
export const shotCues = (shot: Shot): Record<string, number> => {
  const s = asFly(shot);
  return s.kind === "fly" ? flyCues(s) : s.kind === "punch" ? punchCues(s) : s.kind === "rail" ? railCues(s) : endCues(s);
};
export const shotTexts = (shot: Shot): Text[] => {
  const s = asFly(shot);
  return s.kind === "fly" ? flyTexts(s) : s.kind === "punch" ? punchTexts(s) : s.kind === "rail" ? railTexts(s) : endTexts(s);
};
/** The shot with each slab as this frame shape shows it (`tallCrop`). */
const framed = (s: FlySpec | PunchSpec | RailSpec | EndSpec, tall: boolean): typeof s =>
  s.kind === "fly" ? { ...s, stations: s.stations.map((x) => ({ ...x, slab: forFrame(x.slab, tall) })) } : s.kind === "rail" ? { ...s, heroes: s.heroes.map((x) => ({ ...x, slab: forFrame(x.slab, tall) })) } : { ...s, slab: forFrame(s.slab, tall) };
const ShotView: React.FC<{ shot: Shot }> = ({ shot }) => {
  const { width, height } = useVideoConfig();
  const s = React.useMemo(() => framed(asFly(shot), height > width), [shot, height, width]);
  return s.kind === "fly" ? <Fly spec={s} /> : s.kind === "punch" ? <Punch spec={s} /> : s.kind === "rail" ? <Rail spec={s} /> : <EndCard spec={s} />;
};

export const filmBeats = (film: FilmDef) => film.shots[film.shots.length - 1].beats[1];
export const filmFrames = (film: FilmDef) => beatF(filmBeats(film));
/** Every text the film shows, in order, for the .srt. */
export const filmTexts = (film: FilmDef): Text[] => film.shots.flatMap(shotTexts).sort((a, b) => a.beats[0] - b.beats[0]);
/** The captures the film's shots name, for staging. */
export const filmCaptures = (film: FilmDef): CapName[] => [
  ...new Set(
    film.shots.flatMap((shot) => {
      const s = asFly(shot);
      return s.kind === "fly" ? s.stations.map((x) => x.slab.cap) : s.kind === "rail" ? s.heroes.map((x) => x.slab.cap) : [s.slab.cap];
    }),
  ),
];
/** Fails the bundle when a film breaks the grid's rules, with the reason. */
export const checkFilm = (film: FilmDef) => {
  const fail = (why: string) => {
    throw new Error(`${film.slug}: ${why}`);
  };
  film.shots.forEach((s, i) => {
    if (s.beats[0] !== (i === 0 ? 0 : film.shots[i - 1].beats[1])) fail(`shot ${i} does not start on the beat the one before ends on`);
    if (!Number.isInteger(s.beats[0]) || !Number.isInteger(s.beats[1])) fail(`shot ${i} is not cut on beats`);
  });
  if (filmBeats(film) % 4 !== 0 || filmBeats(film) > BED.beats) fail(`its length must be whole bars, at most ${BED.beats} beats`);
  const seconds = filmFrames(film) / FPS;
  if (seconds < 25 || seconds > 40) fail(`${seconds.toFixed(1)} s is outside 25-40 s`);
};

// ── Sound: every effect is pinned to a shot's cue; the bed has its own switch.
const measured = Object.fromEntries(manifest.assets.map((a) => [a.file, a.analysis])) as Record<string, { energy_peak_seconds: number; active_start_seconds: number; duration_seconds: number }>;
interface Placed { at: number; file: string; volume: number; what: string; from: number; beat?: number }
const ladder = (i: number, n: number, from: number, to: number) => from + ((to - from) * i) / Math.max(1, n - 1);
/** The sounds each kind of shot brings, at the promo's final levels. */
const shotSfx = (shot: Shot): Omit<FilmSfx, "shot">[] => {
  const s = asFly(shot);
  const cues = shotCues(s);
  if (s.kind === "fly")
    return [
      ...(s.title ? [{ cue: "title", sound: "swish" as const, volume: 0.22, what: "the title arrives" }] : []),
      ...s.land.map((_, i) => ({ cue: `flight${i + 1}`, sound: i % 2 === 0 ? ("whooshA" as const) : ("whooshB" as const), volume: 0.85, what: `flight to station ${i + 1}`, offset: 8 })),
      ...(cues.whip === undefined ? [] : [{ cue: "whip", sound: "swish" as const, volume: 0.8, what: "whip-pan out", offset: 3 }]),
    ];
  if (s.kind === "punch")
    return [
      { cue: "punchStart", sound: "whooshA", volume: 0.7, what: "the crash zoom leaves" },
      { cue: "punch", sound: "impact", volume: 0.42, what: "the crash zoom lands" },
      ...(cues.tap === undefined ? [] : [{ cue: "tap", sound: "tap" as const, volume: 0.6, what: "the tap" }]),
      { cue: "pullBack", sound: "whooshB", volume: 0.85, what: "the pull back", offset: 10 },
    ];
  if (s.kind === "rail")
    return s.heroes.flatMap((_, k) => [
      { cue: `slide${k}`, sound: k % 2 === 0 ? ("whooshA" as const) : ("whooshB" as const), volume: ladder(k, s.heroes.length, 0.9, 0.75), what: `the rail moves to stop ${k}`, offset: 5 },
      { cue: `land${k}`, sound: "softHit" as const, volume: ladder(k, s.heroes.length, 0.8, 0.6), what: `slab ${k} lifts` },
    ]);
  return [
    { cue: "markLand", sound: "riserHit", volume: 0.55, what: "a rise, the mark lands" },
    { cue: "wordmarkIn", sound: "shimmer", volume: 0.7, what: "the wordmark presses in", by: "start" },
  ];
};
/** Where each sound starts: its cue, minus where the sound sits inside its file (its loudest 10 ms, or its first sound). */
export const filmSfx = (film: FilmDef): Placed[] =>
  [
    ...film.shots.flatMap((shot, i) => [
      // A shot that brakes in from a pan nobody whipped out of brings its own swish.
      ...("enter" in shot && shot.enter === "whip" && !(i > 0 && "exit" in film.shots[i - 1] && (film.shots[i - 1] as FlySpec).exit === "whip") ? [{ shot: i, cue: "enter", sound: "swish" as const, volume: 0.7, what: "braking in", offset: 2 }] : []),
      ...shotSfx(shot).map((x) => ({ ...x, shot: i })),
    ]),
    ...(film.sfx ?? []),
  ].map((x: FilmSfx) => {
    const local = shotCues(film.shots[x.shot])[x.cue];
    if (local === undefined) throw new Error(`${film.slug}: shot ${x.shot} has no cue ${x.cue}`);
    const at = beatF(film.shots[x.shot].beats[0]) + local + (x.offset ?? 0);
    const file = SFX_FILES[x.sound];
    const lag = (x.by === "start" ? measured[file].active_start_seconds : measured[file].energy_peak_seconds) * FPS;
    return { at, file, volume: x.volume, what: x.what, from: Math.max(0, Math.round(at - lag)) };
  });
/** The cuts and the moves that are pinned to a beat, for the check after a render (analysis/sync.py). */
export const filmBeatActions = (film: FilmDef) =>
  film.shots.flatMap((shot, i) => {
    const s = asFly(shot);
    const from = beatF(s.beats[0]);
    const cues = shotCues(s);
    return [
      ...(i > 0 ? [{ what: `cut to shot ${i} (${shot.kind})`, frame: from, beat: s.beats[0] }] : []),
      ...(s.kind === "fly" ? s.land.map((b, k) => ({ what: `flight ${k + 1} lands`, frame: from + cues[`land${k + 1}`], beat: b })) : []),
      ...(s.kind === "punch" ? [{ what: "crash zoom lands", frame: from + cues.punch, beat: s.hit }] : []),
      ...(s.kind === "rail" ? s.land.slice(1).map((b, k) => ({ what: `rail stop ${k + 1} lands`, frame: from + cues[`land${k + 1}`], beat: b })) : []),
      ...(s.kind === "end" ? [{ what: "mark lands", frame: from + cues.markLand, beat: s.mark }] : []),
    ];
  });

const BED_VOLUME = 0.44;
const Sound: React.FC<{ film: FilmDef; bgm: boolean; sfx: boolean }> = ({ film, bgm, sfx }) => {
  const frame = useCurrentFrame();
  const total = filmFrames(film);
  // The track is quieter while its drums come in (beats 0-16): one and a half times the bed level there. Two seconds of fade at the end.
  const level = interpolate(frame, [0, 8, beatF(BED.full - 2), beatF(BED.full), total - 60, total - 2], [0, 1.5, 1.5, 1, 1, 0], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  return (
    <>
      {bgm && <Audio src={staticFile(BED.file)} volume={BED_VOLUME * level} />}
      {sfx &&
        filmSfx(film).map((x, i) => (
          <Sequence key={i} name={x.what} from={x.from} durationInFrames={Math.max(1, Math.min(Math.ceil(measured[x.file].duration_seconds * FPS) + 2, total - x.from))}>
            <Audio src={staticFile(`promo/audio/sfx/${x.file}`)} volume={x.volume} />
          </Sequence>
        ))}
    </>
  );
};

/** The film as a component: `bgm` switches the music bed, `sfx` the effects. */
export const filmComponent = (film: FilmDef): React.FC<{ bgm?: boolean; sfx?: boolean }> => {
  checkFilm(film);
  return ({ bgm = true, sfx = true }) => (
    <Tone.Provider value={film.tone}>
      <AbsoluteFill style={{ background: C.stage }}>
        {film.shots.map((shot, i) => (
          <Sequence key={i} name={`${i} ${shot.kind}`} from={beatF(shot.beats[0])} durationInFrames={shotFrames(shot.beats)}>
            <ShotView shot={shot} />
          </Sequence>
        ))}
        <Sound film={film} bgm={bgm} sfx={sfx} />
      </AbsoluteFill>
    </Tone.Provider>
  );
};
