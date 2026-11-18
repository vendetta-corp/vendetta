//! The harness shot: the dev world's nine agent cards as a stack on a dark table, an orbit,
//! the light crossing to the empty overview, the deal into the real lanes, the rise to the full board.
import React from "react";
import { AbsoluteFill, Easing, Img, interpolate, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import { C, EASE, SANS, ramp } from "../lib/look";
import { PageCam, type CamState } from "../lib/PageCam";
import { Caption } from "../lib/Caption";
import { TEXT, dur, localBeat, textSpan } from "../timeline";
import layout from "../../assets/textures/promo/layout.json";

const TEX = "promo/textures/promo";
const PAGE_W = layout.pageW;
const PAGE_H = layout.pageH;
const END = dur("harness");
const CLAMP = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;

// The deal runs lane by lane, top to bottom: the stack's top card goes first.
const ORDER = ["k-t3", "k-t2", "k-t1", "k-t5", "k-t6", "k-t8", "k-t4", "k-t7", "k-seed"] as const;
const N = ORDER.length;

// The stack lies on the table to the right of the window (page pixels).
const SLAB = { w: 289.28, h: 142.22 };
const PILE = { x: 1600, bottom: 478 };
const PILE_CX = PILE.x + SLAB.w / 2;
const PILE_CY = PILE.bottom - SLAB.h / 2;
/** A card's thickness in the stack. */
const STEP = 7;
const SIDES = [
  { z: 1.4, color: "#6c6c70" },
  { z: 2.8, color: "#4c4c4f" },
  { z: 4.2, color: C.paper3 },
  { z: 5.6, color: C.rule2 },
];

// The cadence: the first deal on beat 40, each interval about four fifths of the one before,
// the last card down on beat 50.
const DEAL_START = localBeat("harness", 40);
const LAST_LAND = localBeat("harness", 50);
const flight = (k: number) => 12 - 0.5 * k;
const RATIO = 0.78;
const FIRST_GAP = ((LAST_LAND - flight(N - 1) - DEAL_START) * (1 - RATIO)) / (1 - RATIO ** (N - 1));

const deck = ORDER.map((id, k) => {
  const box = layout.cards[id];
  const cue = Math.round(DEAL_START + (FIRST_GAP * (1 - RATIO ** k)) / (1 - RATIO));
  return {
    id, k, x: box.x, y: box.y, w: box.w, h: box.h,
    cue,
    land: Math.round(cue + flight(k)),
    // Deterministic disorder of a hand-squared stack.
    px: PILE.x + (((k * 7) % 9) - 4) * 1.1,
    py: PILE.bottom - box.h + (((k * 5) % 7) - 3) * 1.1,
    protZ: (((k * 11) % 7) - 3) * 0.6,
    pz: (N - k) * STEP,
  };
});

const ANT = { from: DEAL_START - 14, to: DEAL_START, pileDown: 40, topPull: 26 };
const LIGHT = { from: DEAL_START - 14, to: DEAL_START + 14 };
const DIVE_EASE = Easing.bezier(0.3, 0, 0.2, 1);
const SETTLE_EASE = Easing.bezier(0.3, 0, 0.25, 1.15);
const HOVER_H = 40;
const SETTLE = 5;

export const HARNESS_CUES: Record<string, number> = {
  orbitStart: 0,
  lightCross: LIGHT.from,
  ...Object.fromEntries(deck.map((c) => [`deal${c.k}`, c.cue])),
  ...Object.fromEntries(deck.map((c) => [`land${c.k}`, c.land])),
  settle: LAST_LAND + SETTLE,
};

// The camera: one monotone cubic Hermite spline per parameter, so speed is continuous through every key.
type Cam = CamState;
const ORBIT_END = localBeat("harness", 39.5);
/** A key past the cut, so the rest on the board is still drifting when the shot ends. */
const AFTER = END + 30;
const FRONT = LAST_LAND + 24;
const ANCHORS: (Cam & { frame: number })[] = [
  { frame: 0, cx: PILE_CX - 30, cy: PILE_CY + 46, zoom: 2.3, rotX: 48, rotY: -30, rotZ: 9, persp: 1100 },
  { frame: ORBIT_END, cx: PILE_CX + 16, cy: PILE_CY + 30, zoom: 2.2, rotX: 42, rotY: 24, rotZ: -6, persp: 1100 },
  { frame: DEAL_START + 38, cx: 810, cy: 470, zoom: 0.96, rotX: 22, rotY: 0, rotZ: 2, persp: 1700 },
  { frame: DEAL_START + 96, cx: 780, cy: 500, zoom: 1.04, rotX: 33, rotY: -3, rotZ: 8, persp: 2500 },
  { frame: LAST_LAND - 14, cx: 740, cy: 490, zoom: 1.06, rotX: 34, rotY: -4, rotZ: 8, persp: 2900 },
  // After the last landing the camera keeps rising to a near-frontal view of the whole window, and drifts closer.
  { frame: FRONT, cx: 722, cy: 440, zoom: 1.15, rotX: 14, rotY: -1, rotZ: 1.6, persp: 3300 },
  { frame: AFTER, cx: 712, cy: 428, zoom: 1.215, rotX: 11, rotY: -4.5, rotZ: 1.1, persp: 3300 },
];
// The tall frame: the orbit closer on the stack, then the camera follows the first card down to its
// lane and travels the lanes with the deal, close enough to read a card, and rises as the last cards
// land to the lanes that hold cards across the width. The board sits above the caption's band throughout.
const ANCHORS_TALL: (Cam & { frame: number })[] = [
  { frame: 0, cx: 1735, cy: 425, zoom: 2.6, rotX: 48, rotY: -30, rotZ: 9, persp: 1100 },
  { frame: ORBIT_END, cx: 1760, cy: 418, zoom: 2.5, rotX: 42, rotY: 24, rotZ: -6, persp: 1100 },
  { frame: DEAL_START + 12, cx: 560, cy: 600, zoom: 1.5, rotX: 32, rotY: 8, rotZ: -14, persp: 1700 },
  { frame: DEAL_START + 77, cx: 700, cy: 640, zoom: 1.3, rotX: 33, rotY: 2, rotZ: -10, persp: 2200 },
  { frame: LAST_LAND - 22, cx: 850, cy: 660, zoom: 1, rotX: 31, rotY: -3, rotZ: -6, persp: 2900 },
  { frame: FRONT, cx: 862, cy: 610, zoom: 0.88, rotX: 16, rotY: -0.5, rotZ: 1.8, persp: 3300 },
  { frame: AFTER, cx: 858, cy: 560, zoom: 0.94, rotX: 10, rotY: -5, rotZ: 0.6, persp: 3300 },
];
const PARAMS = ["cx", "cy", "zoom", "rotX", "rotY", "rotZ", "persp"] as const;
const hermite = (xs: number[], ys: number[]) => {
  const n = xs.length;
  const d = xs.slice(0, -1).map((x, i) => (ys[i + 1] - ys[i]) / (xs[i + 1] - x));
  const m = xs.map((_, i) => (i === 0 ? d[0] : i === n - 1 ? 0 : d[i - 1] * d[i] <= 0 ? 0 : (d[i - 1] + d[i]) / 2));
  for (let i = 0; i < n - 1; i++) {
    if (d[i] === 0) { m[i] = 0; m[i + 1] = 0; continue; }
    const a = m[i] / d[i], b = m[i + 1] / d[i], h = a * a + b * b;
    if (h > 9) { const k = 3 / Math.sqrt(h); m[i] = k * a * d[i]; m[i + 1] = k * b * d[i]; }
  }
  return (x: number) => {
    if (x <= xs[0]) return ys[0];
    if (x >= xs[n - 1]) return ys[n - 1];
    let i = 0;
    while (i < n - 2 && x > xs[i + 1]) i++;
    const h = xs[i + 1] - xs[i];
    const t = (x - xs[i]) / h;
    const t2 = t * t, t3 = t2 * t;
    return (2 * t3 - 3 * t2 + 1) * ys[i] + (t3 - 2 * t2 + t) * h * m[i] + (-2 * t3 + 3 * t2) * ys[i + 1] + (t3 - t2) * h * m[i + 1];
  };
};
const curves = (anchors: (Cam & { frame: number })[]) => Object.fromEntries(PARAMS.map((p) => [p, hermite(anchors.map((k) => k.frame), anchors.map((k) => k[p]))])) as Record<(typeof PARAMS)[number], (x: number) => number>;
const CURVES = curves(ANCHORS);
const CURVES_TALL = curves(ANCHORS_TALL);
const camAt = (f: number, tall = false) => Object.fromEntries(PARAMS.map((p) => [p, (tall ? CURVES_TALL : CURVES)[p](f)])) as unknown as Cam;

// Brushed graphite: seeded turbulence, very low frequency along x, high along y.
const BRUSH_TILE = (() => {
  const svg =
    `<svg xmlns='http://www.w3.org/2000/svg' width='640' height='640'>` +
    `<filter id='b' x='0' y='0' width='100%' height='100%' color-interpolation-filters='sRGB'>` +
    `<feTurbulence type='fractalNoise' baseFrequency='0.0018 0.62' numOctaves='3' seed='11' stitchTiles='stitch'/>` +
    `<feColorMatrix type='matrix' values='0 0 0 0 1  0 0 0 0 1  0 0 0 0 1  0.2 0.2 0.2 0 -0.25'/>` +
    `</filter><rect width='100%' height='100%' filter='url(#b)'/></svg>`;
  return `url("data:image/svg+xml;utf8,${encodeURIComponent(svg)}")`;
})();
/** How far the table reaches past the page on every side. */
const T = 2600;

// The caption's phrases arrive with the landings.
// `tall` is the phrase's line in the tall frame, where the caption wraps to four.
const PHRASES: { text: string; card: number; line: 0 | 1; tall: number; mark?: string }[] = [
  { text: "Claude Code,", card: 0, line: 0, tall: 0, mark: "claude" },
  { text: "Codex,", card: 1, line: 0, tall: 0, mark: "codex" },
  { text: "omp,", card: 2, line: 0, tall: 1, mark: "omp" },
  { text: "OpenCode,", card: 3, line: 0, tall: 1, mark: "opencode" },
  { text: "Gemini CLI", card: 4, line: 1, tall: 2, mark: "gemini" },
  { text: "and Aider,", card: 5, line: 1, tall: 2, mark: "aider" },
  { text: "side by side", card: 7, line: 1, tall: 3 },
];
if (PHRASES.map((p) => p.text).join(" ") !== TEXT.harness.text) throw new Error("harness caption differs from TEXT.harness");

const Names: React.FC = () => {
  const frame = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const at = textSpan("harness", "harness");
  if (frame < at.from - 1) return null;
  const band = ramp(frame, at.from, at.from + 8);
  return (
    <div style={{ position: "absolute", left: 0, right: 0, bottom: tall ? 300 : 26, display: "flex", justifyContent: "center", pointerEvents: "none" }}>
      <div
        style={{
          fontFamily: SANS, fontWeight: 500, fontSize: tall ? 68 : 60, lineHeight: 1.16, letterSpacing: "-0.015em", color: C.ink, padding: tall ? "16px 40px 22px" : "13px 34px 17px", borderRadius: 8, textAlign: tall ? "center" : undefined,
          background: `rgba(11,11,13,${0.86 * band})`, boxShadow: `0 0 0 1px rgba(255,255,255,${0.08 * band})`,
        }}
      >
        {(tall ? [0, 1, 2, 3] : [0, 1]).map((line) => (
          <div key={line} style={{ whiteSpace: "nowrap" }}>
            {PHRASES.filter((p) => (tall ? p.tall : p.line) === line).map((p, i) => {
              const from = Math.max(at.from, deck[p.card].land);
              const t = ramp(frame, from, from + 14);
              return (
                <span key={i} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${(1 - t) * 0.38}em)`, filter: t < 1 ? `blur(${(1 - t) * 14}px)` : undefined }}>
                  {i > 0 ? " " : ""}
                  {p.text.startsWith("and ") ? "and " : ""}
                  {/* The harness's mark, cut from the board's own cards. */}
                  {p.mark && <Img src={staticFile(`${TEX}/mark-${p.mark}.png`)} style={{ height: "0.74em", width: "0.74em", objectFit: "contain", verticalAlign: "-0.06em", marginRight: "0.2em" }} />}
                  {p.text.replace(/^and /, "")}
                </span>
              );
            })}
          </div>
        ))}
      </div>
    </div>
  );
};

export const Harness: React.FC = () => {
  const frame = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const cam = camAt(frame, tall);

  // The light opens from the stack across the board as a soft-edged circle.
  const lightUp = interpolate(frame, [LIGHT.from, LIGHT.to], [0, 1], { ...CLAMP, easing: Easing.bezier(0.5, 0, 0.6, 1) });
  const holeR = 3200 * lightUp;
  const feather = 500 + 800 * lightUp;
  const holeMask = lightUp > 0 ? `radial-gradient(circle at ${PILE_CX}px ${PILE_CY}px, transparent ${holeR.toFixed(0)}px, #000 ${(holeR + feather).toFixed(0)}px)` : undefined;
  // The finished page takes over from the landed cutouts, and the frame's vignette opens as the window fills it.
  const whole = ramp(frame, LAST_LAND + SETTLE + 2, LAST_LAND + SETTLE + 12, EASE.inOut);
  const front = ramp(frame, LAST_LAND - 14, FRONT, EASE.inOut);

  // Anticipation, once for the whole deal: the stack presses down, its top card draws back, both release on the first deal.
  const antT = interpolate(frame, [ANT.from, ANT.to], [0, 1], { ...CLAMP, easing: Easing.out(Easing.quad) }) * (1 - ramp(frame, ANT.to, ANT.to + 7));

  const inPileCount = deck.filter((c) => frame < c.cue).length;

  const tableBg = [
    `radial-gradient(${900 + 1500 * lightUp}px ${700 + 1300 * lightUp}px at ${T + PILE_CX - 1000 * lightUp}px ${T + PILE_CY + 20 * lightUp}px, rgba(236,236,244,${0.17 - 0.05 * lightUp}), rgba(226,226,234,0.06) 45%, transparent 70%)`,
    `linear-gradient(104deg, transparent ${T + PILE_CX - 1600}px, rgba(226,226,232,0.03) ${T + PILE_CX - 500}px, rgba(244,244,250,0.055) ${T + PILE_CX}px, rgba(226,226,232,0.025) ${T + PILE_CX + 600}px, transparent ${T + PILE_CX + 1800}px)`,
    `${BRUSH_TILE} 0 0 / 640px 640px repeat`,
    "linear-gradient(115deg, #1f1f23 0%, #27272b 30%, #1c1c20 56%, #232327 80%, #18181b 100%)",
  ].join(", ");
  const tableMask = `radial-gradient(ellipse 2600px 2300px at ${T + 900}px ${T + PAGE_H / 2}px, #000 40%, transparent 100%)`;

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
        <PageCam pageW={PAGE_W} pageH={PAGE_H} cam={cam}>
          {/* The table, fading into the dark far away. */}
          <div style={{ position: "absolute", left: -T, top: -T, width: PAGE_W + 2 * T, height: PAGE_H + 2 * T, background: tableBg, WebkitMaskImage: tableMask, maskImage: tableMask }} />

          {/* The stack's contact shadow on the table. */}
          {inPileCount > 0 && (
            <div
              style={{
                position: "absolute", left: PILE.x - 16, top: PILE.bottom - SLAB.h - 6 + ANT.pileDown * antT, width: SLAB.w + 60, height: SLAB.h + 54, borderRadius: 30,
                background: "rgba(0,0,0,0.85)", filter: `blur(${10 + inPileCount * 2}px)`, opacity: 0.35 + 0.06 * inPileCount,
              }}
            />
          )}

          {/* The window: the real overview with its cards hidden, dark until the light reaches it. */}
          <div style={{ position: "absolute", left: 0, top: 0, width: PAGE_W, height: PAGE_H, borderRadius: 8, overflow: "hidden", background: C.paper, boxShadow: "0 0 0 1px rgba(255,255,255,0.16), 0 40px 120px rgba(0,0,0,0.8), 0 8px 30px rgba(0,0,0,0.6)" }}>
            <Img src={staticFile(`${TEX}/backplate.png`)} style={{ position: "absolute", width: PAGE_W, height: PAGE_H }} />
            {lightUp < 1 && <div style={{ position: "absolute", inset: 0, background: "rgba(6,6,8,0.84)", WebkitMaskImage: holeMask, maskImage: holeMask }} />}
          </div>

          {/* Ground shadows of the cards in the air. */}
          {deck.map((c) => {
            if (frame < c.cue || frame >= c.land + SETTLE) return null;
            const diveT = interpolate(frame, [c.cue, c.land], [0, 1], { ...CLAMP, easing: DIVE_EASE });
            const settleT = interpolate(frame, [c.land, c.land + SETTLE], [0, 1], { ...CLAMP, easing: EASE.out });
            const z = (interpolate(diveT, [0, 1], [c.pz, HOVER_H]) + Math.sin(diveT * Math.PI) * 110) * (1 - settleT);
            return (
              <div
                key={c.id}
                style={{
                  position: "absolute", left: c.x + (c.px - c.x) * (1 - diveT) + z * 0.1, top: c.y + (c.py - c.y) * (1 - diveT) + z * 0.22, width: c.w, height: c.h, borderRadius: 10,
                  background: "#000", filter: `blur(${(3 + z * 0.16).toFixed(1)}px)`, opacity: (0.5 - 0.22 * Math.min(1, z / 150)) * (1 - settleT),
                }}
              />
            );
          })}

          {/* The nine cards: stacked from the bottom card up, so the top card paints last. */}
          {[...deck].reverse().map((c) => {
            const { cue, land } = c;
            const inPile = frame < cue;
            const isLanded = frame >= land + SETTLE;
            const diveT = interpolate(frame, [cue, land], [0, 1], { ...CLAMP, easing: DIVE_EASE });
            const settleT = interpolate(frame, [land, land + SETTLE], [0, 1], { ...CLAMP, easing: SETTLE_EASE });
            const dx = (c.px - c.x) * (1 - diveT);
            const dy = (c.py - c.y) * (1 - diveT);
            const rotFlight = c.protZ * (1 - diveT);
            const arcT = Math.sin(diveT * Math.PI);
            const z = inPile ? c.pz : Math.max(0.2, (interpolate(diveT, [0, 1], [c.pz, HOVER_H]) + arcT * 110) * (1 - settleT));
            const press = interpolate(frame, [land + SETTLE - 2, land + SETTLE - 1, land + SETTLE], [1, 0.996, 1], CLAMP);
            const scale = (1 + arcT * 0.06) * press;
            const antDy = inPile ? ANT.pileDown * antT : 0;
            const antPull = c.k === 0 && inPile ? ANT.topPull * antT : 0;
            const transform = isLanded
              ? "translate3d(0px, 0px, 0px)"
              : inPile
                ? `translate3d(${c.px - c.x + antPull}px, ${c.py - c.y + antDy}px, ${c.pz}px) rotateZ(${c.protZ}deg)`
                : `translate3d(${dx}px, ${dy}px, ${z}px) rotateZ(${rotFlight}deg) scale(${scale})`;
            // The card's thickness: full in the stack, gone by the time it lands in its slot.
            const thick = inPile ? 1 : 1 - Math.min(1, diveT * 1.6);
            const slabW = c.w + (SLAB.w - c.w) * thick;
            const slabH = c.h + (SLAB.h - c.h) * thick;
            // A lit edge while the card is an object; it fades as the card becomes part of the page.
            const rim = isLanded ? 0 : inPile ? 0.2 : 0.2 * (1 - settleT);
            const dist = Math.hypot(c.x + c.w / 2 - PILE_CX, c.y + c.h / 2 - PILE_CY);
            const dark = lightUp < 1 ? Math.min(1, Math.max(0, (dist - holeR) / feather)) * 0.84 : 0;
            const shade = inPile ? 0 : diveT > 0.6 ? dark * Math.min(1, (diveT - 0.6) / 0.4) : 0;
            const showGhost = diveT > 0.02 && diveT < 0.98;
            const face = <Img src={staticFile(`${TEX}/card-${c.id}.png`)} style={{ position: "absolute", inset: 0, width: "100%", height: "100%" }} />;
            return (
              <React.Fragment key={c.id}>
                {showGhost && (
                  <div
                    style={{
                      position: "absolute", left: c.x, top: c.y, width: c.w, height: c.h, borderRadius: 8, overflow: "hidden",
                      transform: `translate3d(${dx + (c.px - c.x) * 0.06}px, ${dy + (c.py - c.y) * 0.06}px, ${z}px) rotateZ(${rotFlight}deg) scale(${scale})`,
                      opacity: 0.28 * (1 - diveT), filter: "blur(7px)",
                    }}
                  >
                    {face}
                  </div>
                )}
                <div style={{ position: "absolute", left: c.x, top: c.y, width: c.w, height: c.h, transform, transformStyle: isLanded ? undefined : "preserve-3d" }}>
                  {thick > 0.01 &&
                    [...SIDES].reverse().map((s) => (
                      <div key={s.z} style={{ position: "absolute", left: 0, bottom: 0, width: slabW, height: slabH, borderRadius: 8, background: s.color, transform: `translateZ(${(-s.z * thick).toFixed(2)}px)` }} />
                    ))}
                  {thick > 0.01 && (slabW > c.w + 0.5 || slabH > c.h + 0.5) && (
                    <div style={{ position: "absolute", left: 0, bottom: 0, width: slabW, height: slabH, borderRadius: 8, background: C.paper, opacity: thick }} />
                  )}
                  <div style={{ position: "absolute", inset: 0, borderRadius: 8, overflow: "hidden" }}>
                    {face}
                    {shade > 0.005 && <div style={{ position: "absolute", inset: 0, background: `rgba(6,6,8,${shade.toFixed(3)})` }} />}
                    {rim > 0.005 && <div style={{ position: "absolute", inset: 0, borderRadius: 8, boxShadow: `inset 0 0 0 1px rgba(255,255,255,${rim.toFixed(3)})` }} />}
                  </div>
                </div>
              </React.Fragment>
            );
          })}

          {whole > 0 && <Img src={staticFile(`${TEX}/page.png`)} style={{ position: "absolute", width: PAGE_W, height: PAGE_H, borderRadius: 8, opacity: whole, transform: "translateZ(0.3px)" }} />}
        </PageCam>

      <AbsoluteFill style={{ pointerEvents: "none", background: `radial-gradient(ellipse 75% 75% at 56% 46%, transparent 45%, rgba(4,4,5,${(0.55 - 0.45 * front).toFixed(3)}) 100%)` }} />
      <Caption text={TEXT.oneHarness.text} at={textSpan("harness", "oneHarness")} bottom={tall ? 360 : 64} size={tall ? 66 : 60} maxWidth={tall ? 960 : 1500} />
      <Names />
    </AbsoluteFill>
  );
};
