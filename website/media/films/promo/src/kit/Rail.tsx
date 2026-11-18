// Rail: device slabs on a rail at three depths sliding sideways at three speeds, stopping on given
// beats. At each stop the near slab (the hero) lifts and its capture plays; its label stands in
// the frame's own layer. From the promo's `apps` (the multiplane card): one drive times a factor
// per layer, an asymmetric in-out per travel, the lift after the landing, speed blur on the near
// layers, a creep through every hold so the rail never rests.
import React from "react";
import { AbsoluteFill, Easing, useCurrentFrame, useVideoConfig } from "remotion";
import { C, EASE, SANS, Stage, Vignette, clamp01, mix, ramp } from "../lib/look";
import { Slab, cap, slabH, type SlabDef } from "./captures";
import { FPS, local, shotFrames, type Text } from "./grid";
import { SpeedBlur } from "./type";

export interface RailHero {
  slab: SlabDef;
  /** The slab's width as a hero: in the wide frame (phones about 600, windows about 1150), and in the tall one (phones about 640, windows about 940). */
  w: number;
  tallW: number;
  /** The label that stands beside the hero while it is lifted. */
  label: string;
  /** The capture's second when the hero lands; it plays on from there at `rate`. */
  from?: number;
  rate?: number;
  /** Wide frame: the part of the slab's height held at the frame's middle (0.5: centred; phones about 0.6 to show their lower half). */
  fy?: number;
}
export interface RailSpec {
  kind: "rail";
  beats: [number, number];
  heroes: RailHero[];
  /** The beat each hero's stop lands on; the first is the shot's first beat (the rail is already moving on the cut). */
  land: number[];
  /** A line that stays at the top through the whole shot. */
  head?: string;
}

const DRIVE_EASE = Easing.bezier(0.45, 0, 0.18, 1);
const FIRST_EASE = Easing.bezier(0.2, 0.7, 0.2, 1);
const TRAVEL = 16;
const LIFT = 12;
const FIRST_RUN = 760;
const CREEP = 0.5;
const FAR = 0.25;
const MID = 0.5;
const HOLD_MID = 22;
const MID_SCALE = 0.62;
const FAR_SCALE = 0.36;

const plan = (spec: RailSpec) => {
  const land = spec.land.map((b, k) => (k === 0 ? 7 : local(spec.beats, b)));
  const slide = land.map((f, k) => (k === 0 ? 0 : f - 10));
  return { land, slide, end: shotFrames(spec.beats) };
};
/** `slideK`: the rail starts toward hero K; `landK`: it lands (on the beat, from the second on). */
export const railCues = (spec: RailSpec): Record<string, number> => {
  const p = plan(spec);
  const cues: Record<string, number> = {};
  p.land.forEach((f, k) => {
    cues[`slide${k}`] = p.slide[k];
    cues[`land${k}`] = f;
  });
  return cues;
};
const labelBeats = (spec: RailSpec, k: number): [number, number] => [k === 0 ? spec.beats[0] + 0.4 : spec.land[k] + 0.2, k < spec.heroes.length - 1 ? spec.land[k + 1] - 0.75 : spec.beats[1]];
export const railTexts = (spec: RailSpec): Text[] => [...(spec.head ? [{ text: spec.head, beats: [spec.beats[0] + 0.25, spec.beats[1]] as [number, number] }] : []), ...spec.heroes.map((h, k) => ({ text: h.label, beats: labelBeats(spec, k) }))];

const scene = (spec: RailSpec, tall: boolean) => {
  const p = plan(spec);
  const N = spec.heroes.length;
  const W = tall ? 1080 : 1920;
  const heroX = tall ? 540 : 1215;
  const w = spec.heroes.map((h) => (tall ? h.tallW : h.w));
  // Each hero's centre on the rail; its neighbours are off the frame at a stop.
  const step = Array.from({ length: N - 1 }, (_, k) => Math.max(heroX + w[k] / 2 + 50, W - heroX + w[k + 1] / 2 + 50));
  const rail = [0];
  for (let k = 1; k < N; k++) rail.push(rail[k - 1] + step[k - 1] + CREEP * (p.land[k] - p.land[k - 1]));
  const driveAt = (f: number) => {
    let d = -CREEP * (p.land[0] + HOLD_MID) - FIRST_RUN * (1 - ramp(f, 0, 15, FIRST_EASE)) + CREEP * f;
    for (let k = 1; k < N; k++) d += step[k - 1] * ramp(f, p.slide[k], p.slide[k] + TRAVEL, DRIVE_EASE);
    return d;
  };
  // Mid layer: a slab right of the hero as the rail lands, passing behind it on the next move.
  const mid = Array.from({ length: N + 1 }, (_, i) => {
    const k = Math.max(0, i - 1);
    const hero = (k + 2 + (i === 0 ? 1 : 0)) % N;
    const s = i === 0 ? (tall ? 60 : 300) : tall ? 965 : 1735 + (k % 2) * 480;
    return { hero, x: s + MID * rail[k], top: tall ? [420, 860, 300, 900][i % 4] : [250, 170, 120, 210][i % 4], at: 1.5 + i };
  });
  // Far layer: staggered rows of small slabs, out of focus.
  const farRows = tall ? 3 : 2;
  const far = Array.from({ length: farRows }, (_, r) => {
    let x = -300 + r * 150;
    const items: { hero: number; w: number; x: number; top: number; at: number }[] = [];
    for (let i = 0; x < driveAt(p.end) * FAR + W + 400; i++) {
      const hero = (i * 2 + r * 3 + (i % 3)) % N;
      const fw = Math.round(w[hero] * FAR_SCALE);
      const fh = slabH(spec.heroes[hero].slab, fw);
      const top = tall ? 250 + r * 495 + (490 - fh) / 2 + ((i % 3) - 1) * 18 : r === 0 ? 96 + (i % 3) * 22 : 610 - (i % 3) * 26;
      items.push({ hero, w: fw, x: x + fw / 2, top, at: 1 + ((i * 7 + r * 3) % 6) });
      x += fw + (fw > 300 ? 50 : 140);
    }
    return items;
  }).flat();
  return { ...p, N, W, tall, heroX, w, rail, driveAt, mid, far };
};

const Label: React.FC<{ text: string; at: { from: number; to: number }; frame: number; last: boolean; tall: boolean; width: number }> = ({ text, at, frame, last, tall, width }) => {
  if (frame < at.from - 1 || (!last && frame > at.to + 9)) return null;
  // In from where the rail comes from, out the way it goes.
  const tin = ramp(frame, at.from, at.from + 11, EASE.out);
  const tout = last ? 0 : ramp(frame, at.to, at.to + 8, EASE.in);
  const soft = (1 - tin) * 10 + tout * 10;
  const short = text.length <= 14;
  return (
    <div
      style={{
        position: "absolute", ...(tall ? { left: 64, bottom: short ? 62 : 54, width: 960 } : { left: 72, top: 0, bottom: 0, width, display: "flex", alignItems: "center" }),
        fontFamily: SANS, fontWeight: 500, fontSize: tall ? (short ? 104 : 70) : short ? 96 : 74, lineHeight: 1.06, letterSpacing: "-0.03em", color: C.ink,
        opacity: Math.min(ramp(frame, at.from, at.from + 6, EASE.out), 1 - tout), transform: `translateX(${((1 - tin) * 190 - tout * 230).toFixed(2)}px)`, filter: soft > 0.2 ? `blur(${soft.toFixed(1)}px)` : undefined,
        textShadow: "0 2px 24px rgba(11,11,13,0.9)", textWrap: "balance",
      }}
    >
      <div>{text}</div>
    </div>
  );
};

export const Rail: React.FC<{ spec: RailSpec }> = ({ spec }) => {
  const frame = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const sc = React.useMemo(() => scene(spec, tall), [spec, tall]);
  const { N, W, heroX, land, slide } = sc;
  const drive = sc.driveAt(frame);
  const v = sc.driveAt(frame + 0.5) - sc.driveAt(frame - 0.5);
  const onScreen = (cx: number, w: number) => cx + w / 2 > -60 && cx - w / 2 < W + 60;
  const headFrom = 8;
  const words = (spec.head ?? "").split(" ");

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      {/* The stage: neutral light behind the hero's place, a faint floor under the rail. */}
      <Stage cx={tall ? 0.5 : 0.63} cy={tall ? 0.5 : 0.44} />
      <div style={{ position: "absolute", left: 0, right: 0, top: tall ? 1500 : 800, height: tall ? 420 : 280, background: "linear-gradient(180deg, rgba(255,255,255,0), rgba(255,255,255,0.028) 45%, rgba(255,255,255,0.008))" }} />

      {/* Far, 0.25x: small, out of focus, dim. */}
      <AbsoluteFill>
        {sc.far.map((it, i) => {
          const cx = it.x - drive * FAR;
          if (!onScreen(cx, it.w + 40)) return null;
          return (
            <div key={i} style={{ position: "absolute", left: 0, top: it.top, transform: `translateX(${(cx - it.w / 2).toFixed(2)}px)`, filter: "blur(5px) brightness(0.92) saturate(0.8)" }}>
              <Slab def={spec.heroes[it.hero].slab} w={it.w} at={it.at} shadow={false} style={{ boxShadow: "0 20px 40px -12px rgba(0,0,0,0.6)" }} />
            </div>
          );
        })}
      </AbsoluteFill>
      {/* Air between far and mid. */}
      <AbsoluteFill style={{ background: "linear-gradient(180deg, rgba(11,11,13,0.3), rgba(11,11,13,0.12) 55%, rgba(11,11,13,0.24))" }} />

      {/* Mid, 0.5x. */}
      <SpeedBlur vx={v * MID} amount={0.1} max={8}>
        {sc.mid.map((it, i) => {
          const w = Math.round(sc.w[it.hero] * MID_SCALE);
          const cx = it.x - drive * MID;
          if (!onScreen(cx, w + 40)) return null;
          return (
            <div key={i} style={{ position: "absolute", left: 0, top: it.top, transform: `translateX(${(cx - w / 2).toFixed(2)}px)`, filter: "blur(2.4px) brightness(0.94) saturate(0.9)" }}>
              <Slab def={spec.heroes[it.hero].slab} w={w} at={it.at} shadow={false} style={{ boxShadow: "0 30px 70px -18px rgba(0,0,0,0.75)" }} />
            </div>
          );
        })}
      </SpeedBlur>

      {/* A scrim for the type, under the near layer: its column in the wide frame, its two bands in the tall one. */}
      <AbsoluteFill style={{ background: tall ? "linear-gradient(180deg, rgba(11,11,13,0.66) 0%, rgba(11,11,13,0.5) 9%, rgba(11,11,13,0) 16%, rgba(11,11,13,0) 82%, rgba(11,11,13,0.5) 89%, rgba(11,11,13,0.66) 100%)" : "linear-gradient(90deg, rgba(11,11,13,0.62) 0%, rgba(11,11,13,0.5) 24%, rgba(11,11,13,0.2) 40%, rgba(11,11,13,0) 52%)" }} />

      {/* Near, 1x: the heroes. */}
      <SpeedBlur vx={v} amount={0.11} max={20}>
        {spec.heroes.map((hero, k) => {
          const cx = heroX + sc.rail[k] - drive;
          if (!onScreen(cx, sc.w[k] * 1.12 + 80)) return null;
          const up = ramp(frame, land[k], land[k] + LIFT, EASE.out) * (k < N - 1 ? 1 - ramp(frame, slide[k + 1], slide[k + 1] + 8, EASE.inOut) : 1);
          const push = clamp01((frame - land[k]) / 50);
          const still = cap(hero.slab.cap).seconds === undefined;
          const w = Math.round(sc.w[k] * (1 + 0.04 * up + (still ? 0.07 : 0.045) * push));
          const h = slabH(hero.slab, w);
          const fy = hero.fy ?? 0.5;
          const top = tall ? (hero.slab.frame === "phone" || hero.slab.frame === "page" ? 985 : 960) - h / 2 - 14 * up : 540 - fy * h - 14 * up + 22 * push * (fy > 0.5 ? -1 : 1);
          const at = Math.max(0, (hero.from ?? 0) + ((frame - land[k]) / FPS) * (hero.rate ?? 1));
          const shadow = `0 ${mix(18, 64, up).toFixed(1)}px ${mix(40, 150, up).toFixed(1)}px ${mix(-14, -30, up).toFixed(1)}px rgba(0,0,0,${mix(0.7, 0.88, up).toFixed(3)})`;
          const ring = `0 0 0 1px rgba(255,255,255,${(0.05 + 0.1 * up).toFixed(3)})`;
          return (
            <div key={k} style={{ position: "absolute", left: 0, top: 0, transform: `translate(${(cx - w / 2).toFixed(2)}px, ${top.toFixed(2)}px)`, filter: up < 0.995 ? `blur(${(3 * (1 - up)).toFixed(2)}px) brightness(${mix(0.8, 1, up).toFixed(3)})` : undefined }}>
              <Slab def={hero.slab} w={w} at={at} shadow={false} style={{ boxShadow: `${hero.slab.frame === "phone" ? `inset 0 0 0 ${Math.max(1.5, w * 0.004)}px ${C.rule2}, ` : `0 0 0 1px ${C.rule2}, `}${ring}, ${shadow}` }} />
            </div>
          );
        })}
      </SpeedBlur>

      <Vignette strength={0.24} />

      {/* The frame's own layer: the type stays while the world moves. */}
      {spec.head && (
        <div style={{ position: "absolute", left: tall ? 64 : 72, top: tall ? 66 : 84, width: tall ? 760 : 520, fontFamily: SANS, fontWeight: 500, fontSize: 60, lineHeight: 1.12, letterSpacing: "-0.02em", color: C.ink2, textShadow: "0 2px 20px rgba(11,11,13,0.9)" }}>
          {words.map((word, i) => {
            const t = ramp(frame, headFrom + i * 3, headFrom + i * 3 + 14);
            return (
              <span key={i} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${((1 - t) * 0.38).toFixed(3)}em)`, filter: t < 1 ? `blur(${((1 - t) * 12).toFixed(1)}px)` : undefined }}>
                {word + (i < words.length - 1 ? " " : "")}
              </span>
            );
          })}
        </div>
      )}
      {spec.heroes.map((hero, k) => {
        const b = labelBeats(spec, k);
        return <Label key={k} text={hero.label} frame={frame} last={k === N - 1} tall={tall} width={Math.max(380, heroX - sc.w[k] / 2 - 72 - 56)} at={{ from: local(spec.beats, b[0]), to: local(spec.beats, b[1]) }} />;
      })}
    </AbsoluteFill>
  );
};

