// The film's look, taken from the product (shared/product-tokens.css, shared/fonts, shared/logo.svg):
// monochrome ink on paper, hairlines, small radii, chroma only for an agent's state.
import React from "react";
import { Easing, continueRender, delayRender, interpolate, staticFile } from "remotion";
import "../../../../../shared/product-tokens.css";

const FACES: [string, string, string][] = [
  ["IBM Plex Sans", "400", "ibm-plex-sans-latin-400-normal.woff2"],
  ["IBM Plex Sans", "500", "ibm-plex-sans-latin-500-normal.woff2"],
  ["JetBrains Mono", "400", "jetbrains-mono-latin-400-normal.woff2"],
];
if (typeof document !== "undefined") {
  document.documentElement.dataset.mode = "dark";
  const handle = delayRender("fonts");
  Promise.all(
    FACES.map(async ([family, weight, file]) => {
      const face = new FontFace(family, `url(${staticFile(`fonts/${file}`)})`, { weight });
      document.fonts.add(await face.load());
    }),
  ).then(() => continueRender(handle));
}
export const SANS = '"IBM Plex Sans", sans-serif';
export const MONO = '"JetBrains Mono", monospace';

/** The product's colours as fixed values (night), for places a CSS variable can't reach (gradients, shadows, canvas). */
export const C = {
  paper: "#171719",
  paper2: "#242426",
  paper3: "#363638",
  ink: "#eeeeef",
  ink2: "#a4a4a6",
  muted: "#848486",
  rule: "#262628",
  rule2: "#3a3a3c",
  terminal: "#0c0d10",
  stage: "#0b0b0d",
  // Day, the same structure: used where the film needs paper under ink.
  dayPaper: "#fbfbfc",
  dayPaper2: "#f0f0f2",
  dayInk: "#151619",
  dayMuted: "#6e7076",
  // An agent's state: the only chroma the product uses.
  live: "oklch(78% 0.17 150)",
  ready: "oklch(76% 0.11 245)",
  ask: "oklch(84% 0.15 88)",
  alarm: "oklch(70% 0.19 25)",
  cursor: "#ff4d5e",
  cursorDay: "#d6293e",
} as const;

/** The product's own curves, and the film's durations at 30 fps. Landings that have weight may pass 1 slightly; fades and slides never bounce. */
export const EASE = {
  out: Easing.bezier(0.16, 1, 0.3, 1),
  inOut: Easing.bezier(0.65, 0, 0.35, 1),
  in: Easing.bezier(0.7, 0, 0.84, 0),
  land: Easing.bezier(0.2, 1.25, 0.35, 1),
};
export const DUR = { micro: 6, short: 12, main: 20, long: 36 };

const CLAMP = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;
/** 0 to 1 between two frames on a curve. */
export const ramp = (frame: number, from: number, to: number, easing: (t: number) => number = EASE.out) => interpolate(frame, [from, to], [0, 1], { ...CLAMP, easing });
export const mix = (a: number, b: number, t: number) => a + (b - a) * t;
export const clamp01 = (t: number) => Math.min(1, Math.max(0, t));

/** Seeded randomness: the same seed gives the same numbers on every render. */
export const mulberry32 = (seed: number) => {
  let a = seed | 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

/** The logo (shared/logo.svg): the VT monogram and its cursor. `ink` colours the letters. */
export const Logo: React.FC<{ height: number; ink?: string; cursor?: string; style?: React.CSSProperties }> = ({ height, ink = C.ink, cursor = C.cursor, style }) => (
  <svg viewBox="0 0 98 64" height={height} width={(height * 98) / 64} style={style}>
    <path fill={ink} d="M4 14h10.5L22 39.5 29.5 14H40L28 50H16Z" />
    <path fill={ink} d="M42 14h33v9H63v27H54V23H42Z" />
    <rect fill={cursor} x="78" y="45" width="18" height="5" />
  </svg>
);

/** A soft film grain and vignette for dark stages, seeded and still. */
export const Vignette: React.FC<{ strength?: number }> = ({ strength = 0.55 }) => (
  <div style={{ position: "absolute", inset: 0, pointerEvents: "none", background: `radial-gradient(ellipse 75% 70% at 50% 48%, transparent 40%, rgba(0,0,0,${strength}) 100%)` }} />
);

/**
 * The film's night stage: graphite lit from above, lighter than the product's own paper so the
 * dark interface stands out against it as an object. `cx`/`cy` place the pool of light (0 to 1).
 */
export const Stage: React.FC<{ cx?: number; cy?: number; level?: number; children?: React.ReactNode }> = ({ cx = 0.5, cy = 0.42, level = 1, children }) => (
  <div style={{ position: "absolute", inset: 0, overflow: "hidden", background: C.stage }}>
    <div style={{ position: "absolute", inset: 0, opacity: level, background: `radial-gradient(ellipse 78% 82% at ${cx * 100}% ${cy * 100}%, #3d3d43 0%, #2a2a2f 34%, #17171a 68%, #0b0b0d 100%)` }} />
    <div style={{ position: "absolute", inset: 0, opacity: 0.5 * level, background: "linear-gradient(to bottom, rgba(255,255,255,0.05) 0%, transparent 30%, transparent 70%, rgba(0,0,0,0.35) 100%)" }} />
    {children}
  </div>
);
