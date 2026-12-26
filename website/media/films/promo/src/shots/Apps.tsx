// apps: a rail of device slabs at three depths sliding sideways at three speeds, stopping seven
// times, every three beats. At each stop the near slab lifts and its capture plays.
// Motion skeleton from the multiplane card: one drive times a factor per layer, the drive's
// asymmetric in-out curve, the hero's lift after the rail lands, speed blur on the near layers.
import React from "react";
import { AbsoluteFill, Easing, useCurrentFrame, useVideoConfig } from "remotion";
import { C, EASE, SANS, Stage, Vignette, clamp01, mix, ramp } from "../lib/look";
import { CAPTURES, Clip, Phone, STILLS, Still, Window, phoneH, windowH } from "../lib/Devices";
import { FPS, TEXT, localBeat, textSpan, type TextName } from "../timeline";

const N = 7;
/** The card's drive curve: a soft start, a fast middle, a long soft landing. */
const DRIVE_EASE = Easing.bezier(0.45, 0, 0.18, 1);
/** The first travel is already moving on the cut. */
const FIRST_EASE = Easing.bezier(0.2, 0.7, 0.2, 1);
const TRAVEL = 10;
const LIFT = 8;
const LAND = Array.from({ length: N }, (_, k) => (k === 0 ? 7 : localBeat("apps", 60 + 3 * k)));
const SLIDE = LAND.map((f, k) => (k === 0 ? 0 : f - 7));
const FIRST_RUN = 760;
/** The rail never rests: a creep through every hold, in near-layer px per frame. */
const CREEP = 1;
/** The lifted slab keeps coming toward the camera through its hold: fast off the landing, never quite at rest. */
const pushAt = (sinceLand: number) => 1 - Math.pow(1 - clamp01(sinceLand / 38), 1.6);
const PUSH = 0.07;
const PUSH_STILL = 0.09;
/** Layer factors: far, mid, near. */
const FAR = 0.25;
const MID = 0.5;
/** Where a hero stops on screen. */
const HERO_X = 1215;

type Kind = "phone" | "page" | "window";
interface Hero { label: TextName; kind: Kind; clip?: keyof typeof CAPTURES; still?: string; w: number; t0: number; fy: number }
const HEROES: Hero[] = [
  { label: "voice", kind: "phone", clip: "voice-note", w: 600, t0: 3.25, fy: 0.6 },
  { label: "listen", kind: "phone", clip: "listen", w: 600, t0: 3.2, fy: 0.61 },
  { label: "marks", kind: "phone", clip: "marks-video", w: 600, t0: 3.9, fy: 0.47 },
  { label: "diffs", kind: "window", clip: "change-diff", w: 1210, t0: 4.5, fy: 0.5 },
  { label: "pages", kind: "page", clip: "page-pinned-web", w: 600, t0: 2.95, fy: 0.385 },
  { label: "schedules", kind: "window", clip: "schedule-history", w: 1210, t0: 2.9, fy: 0.49 },
  { label: "timers", kind: "phone", still: STILLS["alert-timer"].file, w: 600, t0: 0, fy: 0.61 },
];

const pageH = (w: number) => Math.round((w - 2 * Math.round(w * 0.03)) * (2532 / 1170) + 2 * Math.round(w * 0.03));
const slabH = (h: Hero, w: number) => (h.kind === "phone" ? phoneH(w) : h.kind === "page" ? pageH(w) : windowH(w, CAPTURES[h.clip!].w, CAPTURES[h.clip!].h));

// Near layer: each hero's centre on the rail. Neighbours are off frame at a stop.
const half = (k: number) => HEROES[k].w / 2;
const STEP = Array.from({ length: N - 1 }, (_, k) => Math.max(HERO_X + half(k) + 50, 1920 - HERO_X + half(k + 1) + 50));
const RAIL_X: number[] = [0];
for (let k = 1; k < N; k++) RAIL_X.push(RAIL_X[k - 1] + STEP[k - 1] + CREEP * (LAND[k] - LAND[k - 1]));
const HOLD_MID = 17;
const driveAt = (f: number) => {
  let d = RAIL_X[0] - CREEP * (LAND[0] + HOLD_MID) - FIRST_RUN * (1 - ramp(f, 0, 15, FIRST_EASE)) + CREEP * f;
  for (let k = 1; k < N; k++) d += STEP[k - 1] * ramp(f, SLIDE[k], SLIDE[k] + TRAVEL, DRIVE_EASE);
  return d;
};
/** The drive at the middle of stop k's hold. */
const STOP = RAIL_X;

// Mid layer: one slab per stop, right of the hero when the rail lands, passing behind it on the next move.
const MID_ITEMS = [
  { hero: 6, s: 300, top: 250, at: 0, k: 0 },
  { hero: 2, s: 1735, top: 170, at: 4.6, k: 0 },
  { hero: 4, s: 1740, top: 120, at: 4.2, k: 1 },
  { hero: 0, s: 1730, top: 210, at: 6, k: 2 },
  { hero: 1, s: 2240, top: 150, at: 6, k: 3 },
  { hero: 2, s: 1745, top: 130, at: 4.6, k: 4 },
  { hero: 0, s: 2260, top: 190, at: 6, k: 5 },
  { hero: 1, s: 1735, top: 160, at: 7, k: 6 },
].map((m) => ({ ...m, x: m.s + MID * STOP[m.k] }));
const MID_SCALE = 0.62;

// Far layer: two staggered rows of small slabs, out of focus.
const FAR_SCALE = 0.36;
const FAR_ORDER = [3, 1, 5, 0, 4, 2, 6, 3, 0, 5, 1, 4, 2, 5, 6, 3];
const FAR_AT = [9, 6, 4, 6, 5, 7, 0, 6.5, 6, 9, 5, 3.5, 9.2, 4, 0, 7];
const FAR_ITEMS = (() => {
  let x = -260;
  return FAR_ORDER.map((hero, i) => {
    const w = HEROES[hero].w * FAR_SCALE;
    const item = { hero, at: FAR_AT[i], x: x + w / 2, top: i % 2 === 0 ? 96 + (i % 3) * 22 : 610 - (i % 3) * 26 };
    x += w + (HEROES[hero].kind === "window" ? 46 : 150);
    return item;
  });
})();

const Capture: React.FC<{ hero: Hero; at: number }> = ({ hero, at }) => (hero.still ? <Still src={hero.still} /> : <Clip name={hero.clip!} at={at} />);

/** A hero's capture on its slab, `w` wide. */
const Slab: React.FC<{ hero: Hero; w: number; at: number; shadow: string; ring?: number }> = ({ hero, w, at, shadow, ring = 0 }) => {
  const edge = `0 0 0 1px rgba(255,255,255,${(0.05 + 0.1 * ring).toFixed(3)})`;
  if (hero.kind === "phone") {
    return (
      <Phone w={w} style={{ boxShadow: `inset 0 0 0 ${Math.max(1.5, w * 0.004)}px ${C.rule2}, ${edge}, ${shadow}` }}>
        <Capture hero={hero} at={at} />
      </Phone>
    );
  }
  if (hero.kind === "page") {
    // The web client at phone width: a plain slab, the capture keeps its square corners' content inside a small radius.
    const pad = Math.round(w * 0.03);
    return (
      <div style={{ width: w, height: pageH(w), boxSizing: "border-box", padding: pad, borderRadius: Math.round(w * 0.075), background: C.paper3, boxShadow: `${edge}, ${shadow}` }}>
        <div style={{ width: "100%", height: "100%", borderRadius: Math.round(w * 0.04), overflow: "hidden", background: C.paper }}>
          <Capture hero={hero} at={at} />
        </div>
      </div>
    );
  }
  const c = CAPTURES[hero.clip!];
  return (
    <Window w={w} capW={c.w} capH={c.h} kind="browser" style={{ boxShadow: `0 0 0 1px ${C.rule2}, ${edge}, ${shadow}` }}>
      <Capture hero={hero} at={at} />
    </Window>
  );
};

/** Horizontal blur in proportion to speed (the card's SpeedBlur): only while the rail travels. */
const SpeedBlur: React.FC<{ vx: number; amount: number; max: number; children: React.ReactNode }> = ({ vx, amount, max, children }) => {
  const id = `apps-speed-${React.useId().replace(/[^a-zA-Z0-9]/g, "")}`;
  const sd = Math.min(max, Math.abs(vx) * amount);
  if (sd < 0.35) return <AbsoluteFill>{children}</AbsoluteFill>;
  return (
    <AbsoluteFill>
      <svg width={0} height={0} style={{ position: "absolute" }} aria-hidden>
        <filter id={id} x="-20%" y="-30%" width="140%" height="160%" colorInterpolationFilters="sRGB">
          <feGaussianBlur stdDeviation={`${sd.toFixed(2)} 0`} />
        </filter>
      </svg>
      <AbsoluteFill style={{ filter: `url(#${id})` }}>{children}</AbsoluteFill>
    </AbsoluteFill>
  );
};

const onScreen = (cx: number, w: number) => cx + w / 2 > -60 && cx - w / 2 < 1980;

const Label: React.FC<{ name: TextName; frame: number; last: boolean; wide: boolean }> = ({ name, frame, last, wide }) => {
  const at = textSpan("apps", name);
  if (frame < at.from - 1 || (!last && frame > at.to + 9)) return null;
  // In from where the rail comes from, out the way it goes.
  const tin = ramp(frame, at.from, at.from + 11, EASE.out);
  const tout = last ? 0 : ramp(frame, at.to, at.to + 8, EASE.in);
  const x = (1 - tin) * 190 - tout * 230;
  const soft = (1 - tin) * 10 + tout * 10;
  return (
    <div
      style={{
        position: "absolute", left: 72, top: 408, width: wide ? 800 : 500, fontFamily: SANS, fontWeight: 640, fontSize: 96, lineHeight: 1.02, letterSpacing: "-0.03em", color: C.ink,
        opacity: Math.min(ramp(frame, at.from, at.from + 6, EASE.out), 1 - tout), transform: `translateX(${x.toFixed(2)}px)`, filter: soft > 0.2 ? `blur(${soft.toFixed(1)}px)` : undefined,
        textShadow: "0 2px 24px rgba(11,11,13,0.9)",
      }}
    >
      {TEXT[name].text}
    </div>
  );
};

const AppsWide: React.FC = () => {
  const frame = useCurrentFrame();
  const drive = driveAt(frame);
  const v = driveAt(frame + 0.5) - driveAt(frame - 0.5);
  const head = textSpan("apps", "apps");
  const words = TEXT.apps.text.split(" ");

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      {/* The stage: neutral light behind the hero's place, a faint floor under the rail. */}
      <Stage cx={0.63} cy={0.44} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 800, height: 280, background: "linear-gradient(180deg, rgba(255,255,255,0), rgba(255,255,255,0.028) 45%, rgba(255,255,255,0.008))" }} />

      {/* Far, 0.25x: small, out of focus, dim. */}
      <AbsoluteFill>
        {FAR_ITEMS.map((it, i) => {
          const hero = HEROES[it.hero];
          const w = Math.round(hero.w * FAR_SCALE);
          const cx = it.x - drive * FAR + 260;
          if (!onScreen(cx, w + 40)) return null;
          return (
            <div key={i} style={{ position: "absolute", left: 0, top: it.top, transform: `translateX(${(cx - w / 2).toFixed(2)}px)`, filter: "blur(5px) brightness(0.92) saturate(0.8)" }}>
              <Slab hero={hero} w={w} at={it.at} shadow="0 20px 40px -12px rgba(0,0,0,0.6)" />
            </div>
          );
        })}
      </AbsoluteFill>
      {/* Air between far and mid. */}
      <AbsoluteFill style={{ background: "linear-gradient(180deg, rgba(11,11,13,0.3), rgba(11,11,13,0.12) 55%, rgba(11,11,13,0.24))" }} />

      {/* Mid, 0.5x. */}
      <SpeedBlur vx={v * MID} amount={0.1} max={8}>
        {MID_ITEMS.map((it, i) => {
          const hero = HEROES[it.hero];
          const w = Math.round(hero.w * MID_SCALE);
          const cx = it.x - drive * MID;
          if (!onScreen(cx, w + 40)) return null;
          return (
            <div key={i} style={{ position: "absolute", left: 0, top: it.top, transform: `translateX(${(cx - w / 2).toFixed(2)}px)`, filter: "blur(2.4px) brightness(0.94) saturate(0.9)" }}>
              <Slab hero={hero} w={w} at={it.at} shadow="0 30px 70px -18px rgba(0,0,0,0.75)" />
            </div>
          );
        })}
      </SpeedBlur>

      {/* A scrim for the type's column, under the near layer. */}
      <AbsoluteFill style={{ background: "linear-gradient(90deg, rgba(11,11,13,0.62) 0%, rgba(11,11,13,0.5) 24%, rgba(11,11,13,0.2) 40%, rgba(11,11,13,0) 52%)" }} />

      {/* Near, 1x: the heroes. */}
      <SpeedBlur vx={v} amount={0.11} max={20}>
        {HEROES.map((hero, k) => {
          const cx = HERO_X + RAIL_X[k] - drive;
          if (!onScreen(cx, hero.w * 1.1 + 80)) return null;
          const up = ramp(frame, LAND[k], LAND[k] + LIFT, EASE.out) * (k < N - 1 ? 1 - ramp(frame, SLIDE[k + 1], SLIDE[k + 1] + 8, EASE.inOut) : 1);
          const push = pushAt(frame - LAND[k]);
          const w = hero.w * (1 + 0.04 * up + (hero.still ? PUSH_STILL : PUSH) * push);
          const h = slabH(hero, Math.round(w));
          const top = 540 - hero.fy * h - 14 * up + 22 * push * (hero.fy > 0.5 ? -1 : 1);
          const at = Math.max(0, hero.t0 + (frame - LAND[k]) / FPS);
          const blur = 3 * (1 - up);
          const shadow = `0 ${mix(18, 64, up).toFixed(1)}px ${mix(40, 150, up).toFixed(1)}px ${mix(-14, -30, up).toFixed(1)}px rgba(0,0,0,${mix(0.7, 0.88, up).toFixed(3)})`;
          return (
            <div key={k} style={{ position: "absolute", left: 0, top: 0, transform: `translate(${(cx - w / 2).toFixed(2)}px, ${top.toFixed(2)}px)`, filter: up < 0.995 ? `blur(${blur.toFixed(2)}px) brightness(${mix(0.8, 1, up).toFixed(3)})` : undefined }}>
              <Slab hero={hero} w={Math.round(w)} at={at} shadow={shadow} ring={up} />
            </div>
          );
        })}
      </SpeedBlur>

      <Vignette strength={0.24} />

      {/* The frame's own layer: the type stays while the world moves. */}
      <div style={{ position: "absolute", left: 72, top: 84, width: 520, fontFamily: SANS, fontWeight: 640, fontSize: 60, lineHeight: 1.12, letterSpacing: "-0.034em", color: C.ink2, textShadow: "0 2px 20px rgba(11,11,13,0.9)" }}>
        {words.map((word, i) => {
          const t = ramp(frame, head.from + i * 2, head.from + i * 2 + 12);
          return (
            <span key={i} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${((1 - t) * 0.38).toFixed(3)}em)`, filter: t < 1 ? `blur(${((1 - t) * 12).toFixed(1)}px)` : undefined }}>
              {word + (i < words.length - 1 ? " " : "")}
            </span>
          );
        })}
      </div>
      {HEROES.map((hero, k) => (
        <Label key={hero.label} name={hero.label} frame={frame} last={k === N - 1} wide={hero.kind !== "window"} />
      ))}
    </AbsoluteFill>
  );
};

// The tall frame (1080 x 1920): the same rail on the same frames, the hero centred and large, the
// headline in a band above it and the stop's label in a band below.
const T_W = 1080;
const T_X = 540;
/** Each hero's width on the rail before its lift, and the height its centre stands at. */
const T_HERO = [
  { w: 627, cy: 985 },
  { w: 627, cy: 985 },
  { w: 627, cy: 985 },
  { w: 919, cy: 960 },
  { w: 637, cy: 985 },
  { w: 919, cy: 960 },
  { w: 625, cy: 985 },
];
const T_STEP = Array.from({ length: N - 1 }, (_, k) => Math.max(T_X + T_HERO[k].w / 2 + 50, T_W - T_X + T_HERO[k + 1].w / 2 + 50));
const T_RAIL: number[] = [0];
for (let k = 1; k < N; k++) T_RAIL.push(T_RAIL[k - 1] + T_STEP[k - 1] + CREEP * (LAND[k] - LAND[k - 1]));
const tallDriveAt = (f: number) => {
  let d = T_RAIL[0] - CREEP * (LAND[0] + HOLD_MID) - FIRST_RUN * (1 - ramp(f, 0, 15, FIRST_EASE)) + CREEP * f;
  for (let k = 1; k < N; k++) d += T_STEP[k - 1] * ramp(f, SLIDE[k], SLIDE[k] + TRAVEL, DRIVE_EASE);
  return d;
};
// Mid layer: a slab enters at the right edge on each stop, stands behind the hero on the next and leaves at the
// left; behind the two windows the slabs show above and below them.
const T_MID = [
  { hero: 6, s: 40, top: 520, at: 0, k: 0 },
  { hero: 1, s: 500, top: 330, at: 6, k: 0 },
  { hero: 2, s: 965, top: 420, at: 4.6, k: 0 },
  { hero: 4, s: 960, top: 860, at: 4.2, k: 1 },
  { hero: 0, s: 965, top: 270, at: 6, k: 2 },
  { hero: 1, s: 960, top: 300, at: 6, k: 3 },
  { hero: 6, s: 690, top: 900, at: 0, k: 3 },
  { hero: 2, s: 965, top: 270, at: 4.6, k: 4 },
  { hero: 0, s: 960, top: 880, at: 6, k: 5 },
  { hero: 4, s: 330, top: 900, at: 4.2, k: 5 },
  { hero: 1, s: 960, top: 480, at: 7, k: 6 },
].map((m) => ({ ...m, x: m.s + MID * T_RAIL[m.k] }));
// Far layer: three staggered rows between the two bands of type.
const T_FAR_ROWS = [
  [3, 1, 5, 0, 4, 2, 6, 3, 0],
  [0, 5, 2, 4, 6, 1, 3, 2, 5],
  [4, 2, 6, 3, 1, 0, 5, 4, 1],
];
const T_FAR = T_FAR_ROWS.flatMap((row, r) => {
  let x = -300 + r * 150;
  return row.map((hero, i) => {
    const w = Math.round(T_HERO[hero].w * FAR_SCALE);
    const h = slabH(HEROES[hero], w);
    const item = { hero, w, at: FAR_AT[(i + r * 5) % FAR_AT.length], x: x + w / 2, top: 250 + r * 495 + (490 - h) / 2 + ((i % 3) - 1) * 18 };
    x += w + (HEROES[hero].kind === "window" ? 50 : 130);
    return item;
  });
});
const tallOnScreen = (cx: number, w: number) => cx + w / 2 > -60 && cx - w / 2 < T_W + 60;

const TallLabel: React.FC<{ name: TextName; frame: number; last: boolean }> = ({ name, frame, last }) => {
  const at = textSpan("apps", name);
  if (frame < at.from - 1 || (!last && frame > at.to + 9)) return null;
  const tin = ramp(frame, at.from, at.from + 11, EASE.out);
  const tout = last ? 0 : ramp(frame, at.to, at.to + 8, EASE.in);
  const x = (1 - tin) * 190 - tout * 230;
  const soft = (1 - tin) * 10 + tout * 10;
  return (
    <div
      style={{
        position: "absolute", left: 64, bottom: 62, whiteSpace: "nowrap", fontFamily: SANS, fontWeight: 640, fontSize: TEXT[name].text.length > 14 ? 86 : 104, lineHeight: 1.02, letterSpacing: "-0.03em", color: C.ink,
        opacity: Math.min(ramp(frame, at.from, at.from + 6, EASE.out), 1 - tout), transform: `translateX(${x.toFixed(2)}px)`, filter: soft > 0.2 ? `blur(${soft.toFixed(1)}px)` : undefined,
        textShadow: "0 2px 24px rgba(11,11,13,0.9)",
      }}
    >
      {TEXT[name].text}
    </div>
  );
};

const AppsTall: React.FC = () => {
  const frame = useCurrentFrame();
  const drive = tallDriveAt(frame);
  const v = tallDriveAt(frame + 0.5) - tallDriveAt(frame - 0.5);
  const head = textSpan("apps", "apps");
  const words = TEXT.apps.text.split(" ");

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      <Stage cx={0.5} cy={0.5} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 1500, height: 420, background: "linear-gradient(180deg, rgba(255,255,255,0), rgba(255,255,255,0.028) 45%, rgba(255,255,255,0.008))" }} />

      {/* Far, 0.25x. */}
      <AbsoluteFill>
        {T_FAR.map((it, i) => {
          const cx = it.x - drive * FAR;
          if (!tallOnScreen(cx, it.w + 40)) return null;
          return (
            <div key={i} style={{ position: "absolute", left: 0, top: it.top, transform: `translateX(${(cx - it.w / 2).toFixed(2)}px)`, filter: "blur(5px) brightness(0.92) saturate(0.8)" }}>
              <Slab hero={HEROES[it.hero]} w={it.w} at={it.at} shadow="0 20px 40px -12px rgba(0,0,0,0.6)" />
            </div>
          );
        })}
      </AbsoluteFill>
      <AbsoluteFill style={{ background: "linear-gradient(180deg, rgba(11,11,13,0.3), rgba(11,11,13,0.12) 55%, rgba(11,11,13,0.24))" }} />

      {/* Mid, 0.5x. */}
      <SpeedBlur vx={v * MID} amount={0.1} max={8}>
        {T_MID.map((it, i) => {
          const hero = HEROES[it.hero];
          const w = Math.round(T_HERO[it.hero].w * MID_SCALE);
          const cx = it.x - drive * MID;
          if (!tallOnScreen(cx, w + 40)) return null;
          return (
            <div key={i} style={{ position: "absolute", left: 0, top: it.top, transform: `translateX(${(cx - w / 2).toFixed(2)}px)`, filter: "blur(2.4px) brightness(0.94) saturate(0.9)" }}>
              <Slab hero={hero} w={w} at={it.at} shadow="0 30px 70px -18px rgba(0,0,0,0.75)" />
            </div>
          );
        })}
      </SpeedBlur>

      {/* Scrims for the two bands of type, under the near layer. */}
      <AbsoluteFill style={{ background: "linear-gradient(180deg, rgba(11,11,13,0.66) 0%, rgba(11,11,13,0.5) 9%, rgba(11,11,13,0) 16%, rgba(11,11,13,0) 85%, rgba(11,11,13,0.5) 91%, rgba(11,11,13,0.66) 100%)" }} />

      {/* Near, 1x: the heroes, centred. */}
      <SpeedBlur vx={v} amount={0.11} max={20}>
        {HEROES.map((hero, k) => {
          const place = T_HERO[k];
          const cx = T_X + T_RAIL[k] - drive;
          if (!tallOnScreen(cx, place.w * 1.12 + 80)) return null;
          const up = ramp(frame, LAND[k], LAND[k] + LIFT, EASE.out) * (k < N - 1 ? 1 - ramp(frame, SLIDE[k + 1], SLIDE[k + 1] + 8, EASE.inOut) : 1);
          const push = pushAt(frame - LAND[k]);
          const w = place.w * (1 + 0.04 * up + (hero.still ? PUSH_STILL : PUSH) * push);
          const h = slabH(hero, Math.round(w));
          const top = place.cy - h / 2 - 14 * up;
          const at = Math.max(0, hero.t0 + (frame - LAND[k]) / FPS);
          const blur = 3 * (1 - up);
          const shadow = `0 ${mix(18, 64, up).toFixed(1)}px ${mix(40, 150, up).toFixed(1)}px ${mix(-14, -30, up).toFixed(1)}px rgba(0,0,0,${mix(0.7, 0.88, up).toFixed(3)})`;
          return (
            <div key={k} style={{ position: "absolute", left: 0, top: 0, transform: `translate(${(cx - w / 2).toFixed(2)}px, ${top.toFixed(2)}px)`, filter: up < 0.995 ? `blur(${blur.toFixed(2)}px) brightness(${mix(0.8, 1, up).toFixed(3)})` : undefined }}>
              <Slab hero={hero} w={Math.round(w)} at={at} shadow={shadow} ring={up} />
            </div>
          );
        })}
      </SpeedBlur>

      <Vignette strength={0.24} />

      <div style={{ position: "absolute", left: 64, top: 66, width: 760, fontFamily: SANS, fontWeight: 640, fontSize: 60, lineHeight: 1.12, letterSpacing: "-0.034em", color: C.ink2, textShadow: "0 2px 20px rgba(11,11,13,0.9)" }}>
        {words.map((word, i) => {
          const t = ramp(frame, head.from + i * 2, head.from + i * 2 + 12);
          return (
            <span key={i} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${((1 - t) * 0.38).toFixed(3)}em)`, filter: t < 1 ? `blur(${((1 - t) * 12).toFixed(1)}px)` : undefined }}>
              {word + (i < words.length - 1 ? " " : "")}
            </span>
          );
        })}
      </div>
      {HEROES.map((hero, k) => (
        <TallLabel key={hero.label} name={hero.label} frame={frame} last={k === N - 1} />
      ))}
    </AbsoluteFill>
  );
};

export const Apps: React.FC = () => {
  const { width, height } = useVideoConfig();
  return height > width ? <AppsTall /> : <AppsWide />;
};

const cues: Record<string, number> = {};
LAND.forEach((f, k) => {
  cues[`slide${k}`] = SLIDE[k];
  cues[`land${k}`] = f;
});
/** Travel starts and landings, in frames of the shot. */
export const APPS_CUES: Record<string, number> = cues;
