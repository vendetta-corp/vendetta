// EndCard: the film is back on the screen it started on, with the conversation where the story
// left it; then the screen recedes and the VT monogram lands on a beat, followed by "Vendetta",
// one line, and the address. The mark's fall, press, flash and letterpress are the promo outro's.
import React from "react";
import { AbsoluteFill, Easing, interpolate, useCurrentFrame, useVideoConfig } from "remotion";
import { C, EASE, Logo, MONO, SANS, Stage, TRACK, TYPE, clamp01, mix, ramp } from "../lib/look";
import { Caption } from "../lib/Caption";
import { Slab, slabH, type SlabDef } from "./captures";
import { local, localSpan, shotFrames, type Text } from "./grid";
import { SpeedBlur } from "./type";

export interface EndSpec {
  kind: "end";
  beats: [number, number];
  /** The film's first screen again, in its last state. */
  slab: SlabDef;
  w: number;
  tallW: number;
  /** The beat the monogram lands on: leave the first screen about three beats before it, and six or more after it. */
  mark: number;
  /** The line under the wordmark. */
  line: string;
  /** A caption over the first screen, before the mark. */
  caption?: Text;
  /** "whip": the screen brakes in from a whip-pan (after a shot that exits "whip"). */
  enter?: "cut" | "whip";
}

const CLAMP = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;
const CRANE_EASE = Easing.bezier(0.3, 0, 0.2, 1);
const PRESS_EASE = Easing.bezier(0.2, 0.75, 0.3, 1);
const WORDMARK = "Vendetta";
const URL = "vendetta.sh";
const brake = (f: number) => 1500 * Math.exp(-Math.max(-1, f) / 3.6);

const plan = (spec: EndSpec) => {
  const ml = local(spec.beats, spec.mark);
  return { end: shotFrames(spec.beats), ml, word: local(spec.beats, spec.mark + 1), line: local(spec.beats, spec.mark + 2.5), url: local(spec.beats, spec.mark + 4) };
};
/** `recede`, `markLand` (on the beat), `wordmarkIn`, `lineIn`, `urlIn`. */
export const endCues = (spec: EndSpec): Record<string, number> => {
  const p = plan(spec);
  return { enter: 0, recede: p.ml - 16, markLand: p.ml, wordmarkIn: p.word, lineIn: p.line, urlIn: p.url };
};
export const endTexts = (spec: EndSpec): Text[] => [
  ...(spec.caption ? [spec.caption] : []),
  { text: WORDMARK, beats: [spec.mark + 1, spec.beats[1]] },
  { text: spec.line, beats: [spec.mark + 3, spec.beats[1]] },
  { text: URL, beats: [spec.mark + 5, spec.beats[1]] },
];

/** Still film grain against banding in the dark gradients. */
const GRAIN = `url("data:image/svg+xml;utf8,${encodeURIComponent(
  "<svg xmlns='http://www.w3.org/2000/svg' width='256' height='256'><filter id='g' x='0' y='0' width='100%' height='100%'><feTurbulence type='fractalNoise' baseFrequency='0.85' numOctaves='2' seed='7' stitchTiles='stitch'/><feColorMatrix type='matrix' values='0.33 0.33 0.33 0 0 0.33 0.33 0.33 0 0 0.33 0.33 0.33 0 0 0 0 0 0 1'/></filter><rect width='100%' height='100%' filter='url(#g)'/></svg>",
)}")`;

export const EndCard: React.FC<{ spec: EndSpec }> = ({ spec }) => {
  const frame = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const p = React.useMemo(() => plan(spec), [spec]);
  const cues = React.useMemo(() => endCues(spec), [spec]);
  const { ml: ML, word: WORD, line: LINE, url: URL_AT, end: END } = p;
  const t = frame - ML;

  // The lockup, sized for the frame: the monogram's letters as tall as the wordmark's capitals, on its baseline.
  const FS = tall ? 128 : 170;
  const WORD_W = FS * (TYPE.wordmark + TRACK * 8);
  const LOGO_H = Math.round(FS * TYPE.cap * (64 / 36));
  const LOGO_LAND_H = tall ? 250 : 292;
  const GAP = tall ? 34 : 46;
  const CX = width / 2;
  const BASE = tall ? 900 : 472;
  const LINE_FS = tall ? 56 : 60;
  const LINE_TOP = BASE + (tall ? 96 : 98);
  const URL_FS = tall ? 60 : 64;

  // The first screen: arrives (braking in, or already pushing on the cut), rests with a drift, then recedes behind the mark.
  const sw = tall ? spec.tallW : spec.w;
  const sh = slabH(spec.slab, sw);
  const recede = ramp(frame, cues.recede, ML + 2, EASE.inOut);
  const whipIn = spec.enter === "whip";
  const bx = whipIn ? brake(frame) : 0;
  const v = whipIn ? brake(frame - 0.5) - brake(frame + 0.5) : 0;
  const settle = whipIn ? 1 : ramp(frame, -10, 24, EASE.out);
  const drift = clamp01(frame / Math.max(1, cues.recede));
  const pushT = ramp(frame, ML - 9, END, EASE.inOut);
  const pump = t >= 0 ? 0.028 * Math.exp(-t / 5) * Math.cos(t * 0.42) : 0;
  const scale = (mix(0.94, 1, settle) + 0.09 * drift) * mix(1, 0.8, recede) * (1 + 0.12 * pushT + pump);
  const rotY = mix(whipIn ? 20 : 14, 1, EASE.inOut(drift)) * (1 - recede);
  const slabY = (tall ? 880 : 500) - (spec.caption ? (tall ? 40 : 30) : 0) + (tall ? 80 : 40) * recede;

  const bloom = interpolate(frame, [ML - 6, ML - 1, ML, ML + 5, ML + 24, END], [0, 0.05, 0.6, 0.28, 0.12, 0.09], CLAMP);
  const flash = interpolate(frame, [ML - 1, ML, ML + 2, ML + 9], [0, 0.13, 0.06, 0], CLAMP);
  const ext = ramp(frame, ML, ML + 9, CRANE_EASE);
  const extFade = 1 - ramp(frame, ML + 7, ML + 16, EASE.inOut);

  // The monogram: falls in large and out of focus, accelerating, and hits on the beat; presses, then makes room.
  const fall = interpolate(frame, [ML - 12, ML], [0, 1], { ...CLAMP, easing: Easing.bezier(0.55, 0, 0.9, 0.5) });
  const press = interpolate(frame, [ML, ML + 2, ML + 8], [0, 1, 0], { ...CLAMP, easing: EASE.inOut });
  const form = ramp(frame, WORD - 3, WORD + 17, EASE.inOut);
  const logoH = mix(LOGO_LAND_H, LOGO_H, form) * (mix(2.5, 1, fall) - 0.035 * press);
  const logoW = (logoH * 98) / 64;
  const settledW = (mix(LOGO_LAND_H, LOGO_H, form) * 98) / 64;
  const lockW = settledW + form * (GAP + WORD_W);
  const left = CX - lockW / 2;
  const logoLeft = left + settledW / 2 - logoW / 2;
  const logoTop = BASE - (logoH * 50) / 64 + (logoH - mix(LOGO_LAND_H, LOGO_H, form)) * (32 / 64 - 14 / 64);
  const cursorIn = ramp(frame, ML + 4, ML + 11, EASE.out);
  const spacing = TRACK + interpolate(frame, [WORD + 20, WORD + 26], [-0.008, 0], { ...CLAMP, easing: CRANE_EASE });
  // The lockup keeps coming closer to the last frame, so the rest is never a still.
  const textPush = 1 + 0.09 * clamp01((frame - ML - 8) / Math.max(1, END - ML - 8));
  const typed = Math.min(URL.length, Math.max(0, Math.floor((frame - URL_AT) / 2) + 1));
  const caretOn = frame >= URL_AT - 1 && frame < URL_AT + 70 && (frame < URL_AT + URL.length * 2 + 2 || Math.floor((frame - URL_AT) / 9) % 2 === 0);
  const lineWords = spec.line.split(" ");

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      <Stage cy={tall ? 0.46 : 0.44} />
      <AbsoluteFill style={{ opacity: bloom, background: `radial-gradient(${tall ? 620 : 820}px 400px at ${CX}px ${BASE - 46}px, rgba(255,255,255,0.5), rgba(255,255,255,0.16) 42%, rgba(255,255,255,0) 74%)` }} />

      <SpeedBlur vx={v} amount={0.085} max={64}>
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div
            style={{
              position: "absolute", left: width / 2 - sw / 2, top: slabY - sh / 2, width: sw, height: sh,
              transform: `translateX(${bx.toFixed(2)}px) rotateY(${rotY.toFixed(3)}deg) scale(${scale.toFixed(5)})`,
              filter: recede > 0.01 ? `brightness(${mix(1, 0.34, recede).toFixed(3)}) blur(${(7 * recede).toFixed(2)}px)` : undefined,
            }}
          >
            <Slab def={spec.slab} w={sw} at={spec.slab.at?.(frame, cues) ?? 0} />
          </div>
        </AbsoluteFill>
      </SpeedBlur>
      {spec.caption && <Caption text={spec.caption.text} at={localSpan(spec.beats, spec.caption)} bottom={tall ? 150 : 64} maxWidth={tall ? 900 : undefined} />}
      <AbsoluteFill style={{ background: C.stage, opacity: 0.35 * recede }} />

      {/* the mark, the line, the address */}
      <AbsoluteFill style={{ transform: `scale(${textPush + pump * 0.6})`, transformOrigin: `${CX}px ${BASE + 48}px` }}>
        {ext > 0 && extFade > 0
          ? [-1, 1].map((s) => <div key={s} style={{ position: "absolute", top: BASE - (LOGO_LAND_H * 18) / 64, height: 1.5, width: (tall ? 300 : 520) * ext, left: s < 0 ? CX - (tall ? 250 : 310) - (tall ? 300 : 520) * ext : CX + (tall ? 250 : 310), background: `linear-gradient(${s < 0 ? 270 : 90}deg, ${C.ink}, rgba(238,238,239,0))`, opacity: extFade * 0.8 }} />)
          : null}
        {frame >= ML - 12 ? (
          <div style={{ position: "absolute", left: logoLeft, top: logoTop, width: logoW, height: logoH, opacity: ramp(frame, ML - 12, ML - 5, EASE.inOut), filter: fall < 0.999 ? `blur(${((1 - fall) * 16).toFixed(2)}px)` : undefined }}>
            <Logo height={logoH} cursor="transparent" style={{ display: "block" }} />
            <div style={{ position: "absolute", left: (logoH * 78) / 64, top: (logoH * 45) / 64, width: ((logoH * 18) / 64) * cursorIn, height: (logoH * 5) / 64, background: C.cursor }} />
          </div>
        ) : null}
        <div style={{ position: "absolute", left: left + settledW + GAP, top: BASE - TYPE.base * FS, height: FS, whiteSpace: "nowrap", fontFamily: SANS, fontWeight: 640, fontSize: FS, lineHeight: 1, letterSpacing: `${spacing}em`, color: C.ink }}>
          {WORDMARK.split("").map((ch, i) => {
            const delay = Math.round(WORD + i * 1.8);
            const q = interpolate(frame, [delay, delay + 8], [0, 1], { ...CLAMP, easing: PRESS_EASE });
            return (
              <span key={i} style={{ display: "inline-block", opacity: q, transform: `translateY(${(1 - q) * 28}px) scale(${1.35 - 0.35 * q})`, filter: q < 0.995 ? `blur(${((1 - q) * 8).toFixed(2)}px)` : undefined }}>
                {ch}
              </span>
            );
          })}
        </div>
        <div style={{ position: "absolute", left: tall ? 70 : 0, right: tall ? 70 : 0, top: LINE_TOP, textAlign: "center", fontFamily: SANS, fontWeight: 640, fontSize: LINE_FS, lineHeight: 1.18, letterSpacing: "-0.03em", color: "#d6d6d8", textWrap: "balance" }}>
          {lineWords.map((word, i) => {
            const q = ramp(frame, LINE + i * 3, LINE + i * 3 + 14);
            return (
              <span key={i} style={{ display: "inline-block", whiteSpace: "pre", opacity: q, transform: `translateY(${(1 - q) * 20}px)`, filter: q < 0.995 ? `blur(${((1 - q) * 6).toFixed(2)}px)` : undefined }}>
                {word + (i < lineWords.length - 1 ? " " : "")}
              </span>
            );
          })}
        </div>
        <div style={{ position: "absolute", left: CX - (URL_FS * 0.6 * URL.length) / 2, top: LINE_TOP + (tall ? 190 : 116), whiteSpace: "pre", fontFamily: MONO, fontSize: URL_FS, lineHeight: 1, color: C.ink }}>
          {frame >= URL_AT ? URL.slice(0, typed) : ""}
          {caretOn ? <span style={{ display: "inline-block", width: URL_FS * 0.5, height: URL_FS * 0.09, marginLeft: URL_FS * 0.06, background: C.ink, opacity: 1 - ramp(frame, URL_AT + 56, URL_AT + 70, EASE.inOut) }} /> : null}
        </div>
      </AbsoluteFill>

      {flash > 0 ? <AbsoluteFill style={{ background: "#fff", opacity: flash }} /> : null}
      <AbsoluteFill style={{ background: "radial-gradient(ellipse 80% 78% at 50% 48%, rgba(0,0,0,0) 56%, rgba(0,0,0,0.42) 100%)", opacity: 0.3 + 0.5 * recede }} />
      <AbsoluteFill style={{ backgroundImage: GRAIN, backgroundSize: "256px 256px", opacity: 0.05, mixBlendMode: "soft-light" }} />
    </AbsoluteFill>
  );
};
