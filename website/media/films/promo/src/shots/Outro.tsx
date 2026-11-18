// outro: the launch group photo. One element from each point the film showed flies in from every
// side and settles around the centre; the camera cranes down; on beat 116 the monogram lands with
// the film's last whole-frame impact; the wordmark, the line and the address follow and rest.
// Motion skeleton from the shot card outro-group-photo-launch (flight curve, stagger, landing press,
// recede, crane then push, sweep, stage light, dust, letterpress), in the product's night look.
import React from "react";
import { AbsoluteFill, Easing, Img, interpolate, staticFile, useCurrentFrame } from "remotion";
import { C, EASE, Logo, MONO, SANS, Stage, mix, mulberry32, ramp } from "../lib/look";
import { CAPTURES, Clip, Phone, STILLS, Still, Window, phoneH, windowH } from "../lib/Devices";
import { TEXT, dur, localBeat, textSpan } from "../timeline";

const END = dur("outro");
const ML = localBeat("outro", 116); // the mark lands
const WORD = textSpan("outro", "wordmark").from;
const LINE = textSpan("outro", "open").from;
const URL = textSpan("outro", "url").from;

const CLAMP = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;
// The card's curves: a flight that really passes 1, a crane that brakes softly, the letterpress.
const FLY_EASE = Easing.bezier(0.34, 1.4, 0.44, 1);
const CRANE_EASE = Easing.bezier(0.3, 0, 0.2, 1);
const PRESS_EASE = Easing.bezier(0.2, 0.75, 0.3, 1);
const FLY = 13;

// The lockup: the monogram's letters are as tall as the wordmark's capitals and share its baseline.
const FS = 170;
const TRACK = -0.02;
const WORD_W = FS * (4.188 + TRACK * 8); // IBM Plex Sans 500 advances of "Vendetta"
const LOGO_H = Math.round(FS * 0.698 * (64 / 36));
const LOGO_LAND_H = 292;
const GAP = 46;
const BASE = 472; // the lockup's baseline
const CX = 960;
const LINE_FS = 60;
const LINE_BASE = 622;
const URL_FS = 64;
const URL_BASE = 742;
const FOCUS = { x: 960, y: 520 };

type Kind = "omp" | "claude" | "phoneQ" | "phoneMarks" | "phoneTimer" | "diff" | "hero" | "card";
interface El {
  key: string;
  kind: Kind;
  file?: string;
  w: number;
  h: number;
  /** The slot: the element's centre at the end of the film. */
  cx: number;
  cy: number;
  rot: number;
  /** Where it flies in from, relative to the slot. */
  dx: number;
  dy: number;
  /** 1 near the camera, lower further back: parallax, dimming and blur follow it. */
  z: number;
  cue: number;
}

const card = (file: string, w: number) => ({ file, w });
const CARD_H = { "card-k-t1.png": 312 / 870, "card-k-t3.png": 429 / 870, "card-k-t4.png": 321 / 870, "hero-k-t2.png": 858 / 1740 } as const;
const winH = (w: number, c: { w: number; h: number }) => windowH(w, c.w, c.h);

// Arrival order follows the film; nearer elements stand in front. The back row bleeds off the frame on purpose.
const SLOTS: Omit<El, "cue">[] = [
  { key: "omp", kind: "omp", w: 500, h: winH(500, CAPTURES["agent-question"]), cx: 290, cy: -30, rot: -3, dx: -760, dy: -80, z: 1 },
  { key: "claude", kind: "claude", w: 540, h: winH(540, STILLS["agent-terminal"]), cx: 1672, cy: 50, rot: 2.5, dx: 820, dy: -140, z: 0.8 },
  { key: "phoneQ", kind: "phoneQ", w: 244, h: phoneH(244), cx: 86, cy: 716, rot: 3.5, dx: -620, dy: 420, z: 1 },
  { key: "hero", kind: "hero", ...card("hero-k-t2.png", 500), h: 500 * CARD_H["hero-k-t2.png"], cx: 604, cy: 914, rot: -2, dx: -160, dy: 600, z: 0.95 },
  { key: "t1", kind: "card", ...card("card-k-t1.png", 400), h: 400 * CARD_H["card-k-t1.png"], cx: 150, cy: 1058, rot: 2, dx: -560, dy: 380, z: 0.5 },
  { key: "diff", kind: "diff", w: 500, h: winH(500, CAPTURES["change-diff"]), cx: 968, cy: 20, rot: -1.5, dx: -120, dy: -640, z: 0.65 },
  { key: "marks", kind: "phoneMarks", w: 244, h: phoneH(244), cx: 1392, cy: 1062, rot: 3, dx: 260, dy: 680, z: 0.85 },
  { key: "t3", kind: "card", ...card("card-k-t3.png", 400), h: 400 * CARD_H["card-k-t3.png"], cx: 1760, cy: 1050, rot: -2, dx: 600, dy: 420, z: 0.45 },
  { key: "timer", kind: "phoneTimer", w: 244, h: phoneH(244), cx: 1830, cy: 694, rot: -3.5, dx: 700, dy: 180, z: 0.9 },
  { key: "t4", kind: "card", ...card("card-k-t4.png", 380), h: 380 * CARD_H["card-k-t4.png"], cx: 1054, cy: 996, rot: 1.5, dx: 80, dy: 520, z: 0.55 },
];
const CUE_OFFSETS = [-3, 3, 8, 13, 18, 22, 26, 30, 33, 36];
const ELS: El[] = SLOTS.map((s, i) => ({ ...s, cue: ML - 55 + CUE_OFFSETS[i] }));

export const OUTRO_CUES: Record<string, number> = {
  gatherStart: Math.max(0, ELS[0].cue),
  ...Object.fromEntries(ELS.map((e, i) => [`land${i}`, e.cue + FLY])),
  markRise: ML - 12,
  markLand: ML,
  wordmarkIn: WORD,
  lineIn: LINE,
  urlIn: URL,
};

// Pale dust, every parameter seeded.
const rnd = mulberry32(116);
const DUST = Array.from({ length: 26 }, (_, i) => ({
  x: rnd() * 1920,
  y0: rnd() * 1080,
  rise: 0.3 + rnd() * 0.5,
  swayAmp: 8 + rnd() * 16,
  swayFreq: 0.02 + rnd() * 0.02,
  phase: rnd() * Math.PI * 2,
  size: 2.2 + (i % 3) * 0.9,
  opacity: 0.22 + rnd() * 0.34,
  kick: 0.5 + rnd(),
}));
const BOKEH = Array.from({ length: 7 }, (_, i) => ({
  x: rnd() * 1920,
  y0: rnd() * 1180,
  rise: 0.6 + rnd() * 0.5,
  size: 16 + (i % 3) * 9,
  opacity: 0.05 + rnd() * 0.05,
  kick: 1.2 + rnd(),
}));

const velocity = (f: (frame: number) => number, frame: number) => f(frame + 0.5) - f(frame - 0.5);

/** Directional motion blur by screen velocity (px per frame), from the card's fixtures. */
const SpeedBlur: React.FC<{ vx: number; vy: number; z: number; amount?: number; max?: number; children: React.ReactNode }> = ({ vx, vy, z, amount = 0.48, max = 34, children }) => {
  const rid = React.useId().replace(/[^a-zA-Z0-9]/g, "");
  const sd = Math.min(max, Math.hypot(vx, vy) * amount);
  const fill: React.CSSProperties = { position: "absolute", inset: 0 };
  if (sd < 0.35) return <div style={{ ...fill, zIndex: z }}>{children}</div>;
  const deg = (Math.atan2(vy, vx) * 180) / Math.PI;
  const id = `speedblur-${rid}`;
  return (
    <div style={{ ...fill, zIndex: z }}>
      <svg width={0} height={0} style={{ position: "absolute" }} aria-hidden>
        <filter id={id} x="-50%" y="-50%" width="200%" height="200%" colorInterpolationFilters="sRGB">
          <feGaussianBlur stdDeviation={`${sd.toFixed(2)} 0`} edgeMode="none" />
        </filter>
      </svg>
      <div style={{ ...fill, transform: `rotate(${deg}deg)`, filter: `url(#${id})` }}>
        <div style={{ ...fill, transform: `rotate(${-deg}deg)` }}>{children}</div>
      </div>
    </div>
  );
};

/** Still film grain against banding in the dark gradients. */
const GRAIN = `url("data:image/svg+xml;utf8,${encodeURIComponent(
  "<svg xmlns='http://www.w3.org/2000/svg' width='256' height='256'><filter id='g' x='0' y='0' width='100%' height='100%'><feTurbulence type='fractalNoise' baseFrequency='0.85' numOctaves='2' seed='7' stitchTiles='stitch'/><feColorMatrix type='matrix' values='0.33 0.33 0.33 0 0 0.33 0.33 0.33 0 0 0.33 0.33 0.33 0 0 0 0 0 0 1'/></filter><rect width='100%' height='100%' filter='url(#g)'/></svg>",
)}")`;

const Body: React.FC<{ el: El }> = ({ el }) => {
  switch (el.kind) {
    case "omp":
      return (
        <Window w={el.w} capW={CAPTURES["agent-question"].w} capH={CAPTURES["agent-question"].h} kind="terminal" label="omp" shadow={false}>
          <Clip name="agent-question" at={9} />
        </Window>
      );
    case "claude":
      return (
        <Window w={el.w} capW={STILLS["agent-terminal"].w} capH={STILLS["agent-terminal"].h} kind="terminal" label="claude" shadow={false}>
          <Still src={STILLS["agent-terminal"].file} />
        </Window>
      );
    case "diff":
      return (
        <Window w={el.w} capW={CAPTURES["change-diff"].w} capH={CAPTURES["change-diff"].h} kind="browser" shadow={false}>
          <Clip name="change-diff" at={6} />
        </Window>
      );
    case "phoneQ":
      return (
        <Phone w={el.w} shadow={false}>
          <Clip name="question-arrives" at={10} />
        </Phone>
      );
    case "phoneMarks":
      return (
        <Phone w={el.w} shadow={false}>
          <Still src={STILLS["marks-video"].file} />
        </Phone>
      );
    case "phoneTimer":
      return (
        <Phone w={el.w} shadow={false}>
          <Still src={STILLS["alert-timer"].file} />
        </Phone>
      );
    default:
      return <Img src={staticFile(`promo/textures/promo/${el.file}`)} style={{ width: el.w, height: el.h, display: "block", borderRadius: 8 }} />;
  }
};

export const Outro: React.FC = () => {
  const frame = useCurrentFrame();
  const t = frame - ML; // frames since the landing

  // Camera: a crane down while the cast gathers, then a slow push that starts from rest and ends at rest.
  const craneT = interpolate(frame, [0, ML - 5], [0, 1], { ...CLAMP, easing: CRANE_EASE });
  const pushT = ramp(frame, ML - 9, END, EASE.inOut);
  const pump = t >= 0 ? 0.028 * Math.exp(-t / 5) * Math.cos(t * 0.42) : 0;
  const camScale = 1.1 - 0.17 * craneT + 0.07 * pushT + pump;
  const camTilt = 7 * (1 - craneT);
  const camY = 46 * (1 - craneT);
  const still = 1 - 0.85 * ramp(frame, END - 34, END, EASE.inOut);
  const shock = t >= 0 ? 1.7 * Math.exp(-t / 6) * Math.sin(t * 0.55) : 0;
  const recede = ramp(frame, ML - 8, ML + 2, EASE.inOut);

  const sweepX = interpolate(frame, [2, 18], [-700, 2320], { ...CLAMP, easing: Easing.bezier(0.4, 0, 0.6, 1) });
  const sweepOpacity = interpolate(frame, [2, 6, 14, 18], [0, 1, 1, 0], CLAMP);
  const bloom = interpolate(frame, [ML - 6, ML - 1, ML, ML + 5, ML + 24, END], [0, 0.05, 0.6, 0.28, 0.12, 0.09], CLAMP);
  const flash = interpolate(frame, [ML - 1, ML, ML + 2, ML + 9], [0, 0.13, 0.06, 0], CLAMP);
  const beam = ramp(frame, 0, 16, EASE.inOut);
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
  // Falling, the monogram is centred on its letters; landed, its letters stand on the baseline.
  const logoTop = BASE - (logoH * 50) / 64 + (logoH - mix(LOGO_LAND_H, LOGO_H, form)) * (32 / 64 - 14 / 64);
  const cursorIn = ramp(frame, ML + 4, ML + 11, EASE.out);
  const spacing = TRACK + interpolate(frame, [WORD + 20, WORD + 26], [-0.008, 0], { ...CLAMP, easing: CRANE_EASE });
  const textPush = 1 + 0.02 * ramp(frame, ML + 8, END, EASE.inOut);

  const url = TEXT.url.text;
  const typed = Math.min(url.length, Math.max(0, Math.floor((frame - URL) / 2) + 1));
  const caretOn = frame >= URL - 1 && frame < URL + 70 && (frame < URL + url.length * 2 + 2 || Math.floor((frame - URL) / 9) % 2 === 0);

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      <Stage cy={0.44} level={0.82 + 0.18 * ramp(frame, 0, 20, EASE.inOut)} />
      {/* stage light: a neutral beam from above, a pool behind the mark */}
      <AbsoluteFill style={{ opacity: beam, background: "radial-gradient(ellipse 46% 78% at 50% -6%, rgba(255,255,255,0.13), rgba(255,255,255,0.045) 50%, rgba(255,255,255,0) 78%)" }} />
      <AbsoluteFill style={{ opacity: bloom, background: `radial-gradient(820px 400px at ${CX}px ${BASE - 46}px, rgba(255,255,255,0.5), rgba(255,255,255,0.16) 42%, rgba(255,255,255,0) 74%)` }} />

      {/* the group photo under the crane */}
      <AbsoluteFill style={{ transform: `perspective(1400px) translateY(${camY}px) rotateX(${camTilt}deg) scale(${camScale})`, transformOrigin: "50% 48%" }}>
        {ELS.map((el, i) => {
          if (frame < el.cue) return null;
          const flyAt = (fr: number) => interpolate(fr, [el.cue, el.cue + FLY], [0, 1], { ...CLAMP, easing: FLY_EASE });
          const f = flyAt(frame);
          const opacity = interpolate(frame, [el.cue, el.cue + 3], [0, 1], CLAMP);
          const ox = el.cx - FOCUS.x;
          const oy = el.cy - FOCUS.y;
          const len = Math.hypot(ox, oy) || 1;
          // Parallax of the push (near elements spread faster), the landing's shock, a slow float.
          const par = 0.05 * el.z * (pushT - 1);
          const bobY = Math.sin(frame * 0.031 + i * 1.7) * 3 * el.z * still;
          const bobR = Math.sin(frame * 0.022 + i * 2.3) * 0.4 * still;
          const x = el.dx * (1 - f) + ox * par + (ox / len) * shock * 9 * el.z;
          const y = el.dy * (1 - f) + oy * par + (oy / len) * shock * 9 * el.z + bobY;
          const rot = el.rot * (2 - f) + bobR;
          const land = interpolate(frame, [el.cue + FLY - 3, el.cue + FLY, el.cue + FLY + 4], [0, 1, 0], CLAMP);
          const scale = (1.22 - 0.22 * f) * (1 - 0.015 * land);
          const vx = velocity((fr) => el.dx * (1 - flyAt(fr)), frame);
          const vy = velocity((fr) => el.dy * (1 - flyAt(fr)), frame);
          const dim = mix(1.06, 0.6 + 0.1 * el.z, recede);
          const soft = (1 - el.z) * 2 * recede;
          return (
            <SpeedBlur key={el.key} vx={vx} vy={vy} z={Math.round(el.z * 20)}>
              <div
                style={{
                  position: "absolute", left: el.cx - el.w / 2, top: el.cy - el.h / 2, width: el.w, height: el.h,
                  zIndex: Math.round(el.z * 20),
                  transform: `translate(${x}px, ${y}px) rotate(${rot}deg) scale(${scale})`,
                  opacity,
                  filter: `brightness(${dim}) saturate(${1 - 0.12 * recede})${soft > 0.05 ? ` blur(${soft.toFixed(2)}px)` : ""}`,
                }}
              >
                <div style={{ width: el.w, height: el.h, borderRadius: el.kind === "card" || el.kind === "hero" ? 8 : undefined, boxShadow: `0 ${18 - 8 * land}px ${50 - 20 * land}px -10px rgba(0,0,0,0.8)${el.kind === "card" || el.kind === "hero" ? `, 0 0 0 1px ${C.rule2}` : ""}` }}>
                  <Body el={el} />
                </div>
              </div>
            </SpeedBlur>
          );
        })}
      </AbsoluteFill>

      {/* pale dust rising in front of the photo; the landing pushes it outward */}
      <AbsoluteFill style={{ opacity: ramp(frame, 0, 24, EASE.inOut) }}>
        {DUST.map((d, i) => {
          const k = t >= 0 ? 60 * d.kick * (1 - Math.exp(-t / 10)) : 0;
          const bx = d.x + Math.sin(frame * d.swayFreq + d.phase) * d.swayAmp;
          const by = (((d.y0 - frame * d.rise) % 1080) + 1080) % 1080;
          const l = Math.hypot(bx - CX, by - BASE) || 1;
          const px = bx + ((bx - CX) / l) * k;
          const py = by + ((by - BASE) / l) * k * 0.6;
          // Dust stays faint over the words once they are there.
          const inside = Math.min(1, Math.max(0, Math.min(670 - Math.abs(px - CX), py - 320, 790 - py) / 70));
          const overText = 1 - 0.8 * inside * ramp(frame, ML - 6, ML + 6, EASE.inOut);
          const twinkle = (0.7 + 0.3 * Math.sin(frame * 0.21 + d.phase * 3)) * overText;
          return <div key={i} style={{ position: "absolute", left: px, top: py, width: d.size, height: d.size, borderRadius: "50%", background: "#ececef", opacity: d.opacity * twinkle, boxShadow: `0 0 ${d.size * 2.5}px ${d.size * 0.6}px rgba(255,255,255,0.28)` }} />;
        })}
        {BOKEH.map((b, i) => {
          const k = t >= 0 ? 60 * b.kick * (1 - Math.exp(-t / 10)) : 0;
          const by = ((((b.y0 - frame * b.rise) % 1180) + 1180) % 1180) - 50;
          const l = Math.hypot(b.x - CX, by - BASE) || 1;
          return <div key={`b${i}`} style={{ position: "absolute", left: b.x + ((b.x - CX) / l) * k, top: by + ((by - BASE) / l) * k * 0.6, width: b.size, height: b.size, borderRadius: "50%", background: "radial-gradient(circle, rgba(255,255,255,0.9) 0%, rgba(255,255,255,0.35) 55%, rgba(255,255,255,0) 72%)", opacity: b.opacity, filter: "blur(2px)" }} />;
        })}
      </AbsoluteFill>

      {/* the opening sweep of light */}
      {sweepOpacity > 0 ? <div style={{ position: "absolute", top: -100, bottom: -100, left: sweepX - 300, width: 600, transform: "skewX(-14deg)", background: "linear-gradient(90deg, rgba(255,255,255,0), rgba(255,255,255,0.11) 50%, rgba(255,255,255,0))", opacity: sweepOpacity }} /> : null}

      {/* the mark, the line, the address */}
      <AbsoluteFill style={{ transform: `scale(${textPush + pump * 0.6})`, transformOrigin: `${FOCUS.x}px ${FOCUS.y}px` }}>
        {ext > 0 && extFade > 0
          ? [-1, 1].map((s) => <div key={s} style={{ position: "absolute", top: BASE - (LOGO_LAND_H * 18) / 64, height: 1.5, width: 520 * ext, left: s < 0 ? CX - 310 - 520 * ext : CX + 310, background: `linear-gradient(${s < 0 ? 270 : 90}deg, ${C.ink}, rgba(238,238,239,0))`, opacity: extFade * 0.8 }} />)
          : null}
        {frame >= ML - 12 ? (
          <div style={{ position: "absolute", left: logoLeft, top: logoTop, width: logoW, height: logoH, opacity: ramp(frame, ML - 12, ML - 5, EASE.inOut), filter: fall < 0.999 ? `blur(${((1 - fall) * 16).toFixed(2)}px)` : undefined }}>
            <Logo height={logoH} cursor="transparent" style={{ display: "block" }} />
            <div style={{ position: "absolute", left: (logoH * 78) / 64, top: (logoH * 45) / 64, width: ((logoH * 18) / 64) * cursorIn, height: (logoH * 5) / 64, background: C.cursor }} />
          </div>
        ) : null}
        <div style={{ position: "absolute", left: left + settledW + GAP, top: BASE - 0.875 * FS, height: FS, whiteSpace: "nowrap", fontFamily: SANS, fontWeight: 500, fontSize: FS, lineHeight: 1, letterSpacing: `${spacing}em`, color: C.ink }}>
          {TEXT.wordmark.text.split("").map((ch, i) => {
            const delay = Math.round(WORD + i * 1.8);
            const p = interpolate(frame, [delay, delay + 8], [0, 1], { ...CLAMP, easing: PRESS_EASE });
            return (
              <span key={i} style={{ display: "inline-block", opacity: p, transform: `translateY(${(1 - p) * 28}px) scale(${1.35 - 0.35 * p})`, filter: p < 0.995 ? `blur(${((1 - p) * 8).toFixed(2)}px)` : undefined }}>
                {ch}
              </span>
            );
          })}
        </div>
        <div style={{ position: "absolute", left: 0, right: 0, top: LINE_BASE - 0.875 * LINE_FS, textAlign: "center", whiteSpace: "nowrap", fontFamily: SANS, fontWeight: 500, fontSize: LINE_FS, lineHeight: 1, letterSpacing: "-0.015em", color: "#d6d6d8" }}>
          {TEXT.open.text.split(" ").map((word, i) => {
            const p = ramp(frame, LINE + i * 3, LINE + i * 3 + 14);
            return (
              <span key={i} style={{ display: "inline-block", marginRight: i < 7 ? "0.26em" : 0, opacity: p, transform: `translateY(${(1 - p) * 20}px)`, filter: p < 0.995 ? `blur(${((1 - p) * 6).toFixed(2)}px)` : undefined }}>
                {word}
              </span>
            );
          })}
        </div>
        <div style={{ position: "absolute", left: CX - (URL_FS * 0.6 * url.length) / 2, top: URL_BASE - 0.88 * URL_FS, whiteSpace: "pre", fontFamily: MONO, fontSize: URL_FS, lineHeight: 1, color: C.ink }}>
          {frame >= URL ? url.slice(0, typed) : ""}
          {caretOn ? <span style={{ display: "inline-block", width: URL_FS * 0.5, height: URL_FS * 0.09, marginLeft: URL_FS * 0.06, background: C.ink, opacity: 1 - ramp(frame, URL + 56, URL + 70, EASE.inOut) }} /> : null}
        </div>
      </AbsoluteFill>

      {/* the landing's flash, neutral white */}
      {flash > 0 ? <AbsoluteFill style={{ background: "#fff", opacity: flash }} /> : null}
      <AbsoluteFill style={{ background: "radial-gradient(ellipse 80% 78% at 50% 48%, rgba(0,0,0,0) 56%, rgba(0,0,0,0.42) 100%)", opacity: 0.3 + 0.5 * recede }} />
      <AbsoluteFill style={{ backgroundImage: GRAIN, backgroundSize: "256px 256px", opacity: 0.05, mixBlendMode: "soft-light" }} />
    </AbsoluteFill>
  );
};
