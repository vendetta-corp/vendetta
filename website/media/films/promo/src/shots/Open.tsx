// open: "REMOTE CONTROL" cut out of Day paper as a window onto the terminal chooser, which drifts
// inside the letters; a breath on beat 4, then an exponential plunge through the T of CONTROL
// that ends, on the shot's last frame, with the chooser covering the frame (left starts there).
// Motion skeleton from the text-as-mask card: wipe-in with a 1.04 settle, the inner drift, the
// breath to 0.965, the log-space t^1.8 rush pinned inside a solid stroke, the content landing on
// an expo-out. The paper is drawn over the capture with the letters punched out of it (an inline
// SVG mask, so the page's Plex Sans is used and the edge stays vector at any scale).
import React from "react";
import { AbsoluteFill, Easing, Img, interpolate, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import { C, EASE, Logo, SANS, mix, ramp } from "../lib/look";
import { STILLS } from "../lib/Devices";
import { H as WIDE_H, TEXT, W as WIDE_W, dur, localBeat } from "../timeline";

// ── The letters. Plex Sans 500 is the heaviest face loaded, so the weight comes from size and a
// same-colour stroke; glyphs are placed one by one (advance widths of the face, in 1/1000 em) so
// the plunge's origin can be computed instead of guessed.
const ADV: Record<string, number> = { R: 655, E: 593, M: 815, O: 711, T: 577, C: 634, N: 714, L: 513 };
const CH = STILLS.chooser;
const MAX_S = 240; // the stem is 66 px with its stroke: 29x covers the frame (reached ten frames before the cut), the rest is speed

/** The chooser capture as it covers the tall frame on the join (open's last frame, left's first): scaled to the frame's height, its left columns in view. */
export const TALL_JOIN = { w: 3310, left: -40, top: 0 } as const;

// One geometry per frame: the wide film's, and the tall cut's (the same card stacked for 1080 x 1920:
// the two words across the width, the subline on two lines, the capture landing on TALL_JOIN).
const geometry = (tall: boolean) => {
  const W = tall ? WIDE_H : WIDE_W;
  const H = tall ? WIDE_W : WIDE_H;
  const FS = tall ? 206 : 320;
  const STROKE = tall ? 10 : 15; // each side
  const TRACK = tall ? 6 : 8;
  const LINES = tall
    ? [
        { word: "REMOTE", base: 850 },
        { word: "CONTROL", base: 1037 },
      ]
    : [
        { word: "REMOTE", base: 478 },
        { word: "CONTROL", base: 768 },
      ];
  const CAP = 0.698 * FS;
  const layout = (word: string) => {
    const xs: number[] = [];
    let x = 0;
    for (const ch of word) {
      xs.push(x);
      x += (ADV[ch] * FS) / 1000 + TRACK;
    }
    const width = x - TRACK;
    return xs.map((v) => v + (W - width) / 2);
  };
  const XS = LINES.map((l) => layout(l.word));
  // The plunge goes through the stem of CONTROL's T (232..345 of its 577 advance, baseline to bar).
  const ORIGIN_X = XS[1][3] + (288.5 * FS) / 1000;
  const ORIGIN_Y = LINES[1].base - (0.598 * FS) / 2;
  const STEM_HALF = (56.5 * FS) / 1000 + STROKE;
  const STEM_UP = ORIGIN_Y - (LINES[1].base - CAP - STROKE); // to the top of the bar
  const STEM_DOWN = LINES[1].base + STROKE - ORIGIN_Y;
  // The capture inside the letters. During the drift it is 1.16x its final size and placed so
  // the first line of letters looks onto the project and activity lists and the second onto the
  // tabs and the live preview; it lands on the cover pose (1920 wide, centred). The tall frame's
  // letters are smaller, so there the capture drifts at 0.62 of its own pixels, the lines over the
  // tabs and the preview, and grows onto TALL_JOIN.
  const COVER_W = tall ? TALL_JOIN.w : W;
  const COVER_H = (COVER_W * CH.h) / CH.w;
  const COVER_LEFT = tall ? TALL_JOIN.left : 0;
  const COVER_TOP = tall ? TALL_JOIN.top : (H - COVER_H) / 2;
  const S0 = tall ? (0.62 * CH.w) / TALL_JOIN.w : 1.16;
  const DRIFT_FROM = tall ? -130 : 250;
  const DRIFT_TO = tall ? -533 : -270;
  const DRIFT_TOP = tall ? 223 : 96;
  return {
    W, H, FS, STROKE, LINES, CAP, XS, ORIGIN_X, ORIGIN_Y, STEM_HALF, STEM_UP, STEM_DOWN, COVER_W, COVER_H, COVER_LEFT, COVER_TOP, S0, DRIFT_FROM, DRIFT_TO, DRIFT_TOP,
    MARK_TOP: tall ? 230 : 104,
    MARK_FS: tall ? 64 : 48,
    SUB_GAP: tall ? 58 : 62,
    SUB_FS: tall ? 92 : 68,
  };
};
type Geo = ReturnType<typeof geometry>;
const GEO = { wide: geometry(false), tall: geometry(true) };

// ── Beats (frames inside the shot).
const LAST = dur("open") - 1; // 110: the plunge is complete here; the next frame is the cut on beat 8
const IN_END = 12; // the headline is whole and readable here
const BREATH0 = localBeat("open", 4);
const BREATH_LEN = 10;
const RUSH0 = BREATH0 + 12;
const NAME = TEXT.wordmark.text;
const HEAD = TEXT.headline.text.slice("Remote control ".length); // "for the agents on your computer"

export const OPEN_CUES: Record<string, number> = { wipe: 0, breath: BREATH0, plunge: RUSH0, impact: LAST + 1 };

const swift = Easing.bezier(0.4, 0, 0.2, 1);
const driftEase = Easing.bezier(0.3, 0, 0.7, 1);
const dollyEase = Easing.bezier(0.3, 0.15, 0.6, 0.9);
const DOLLY = 0.055; // the camera closes in on the lockup through the hold
const about = (v: number, c: number, k: number) => c + (v - c) * k;
const CLAMP = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;

const Letters: React.FC<{ g: Geo; fill: string; stroke: string; wipe: number[] }> = ({ g: { LINES, XS, FS, STROKE }, fill, stroke, wipe }) => (
  <>
    {LINES.map((l, i) => (
      <g key={i} clipPath={wipe[i] < 1 ? `url(#open-wipe-${i})` : undefined}>
        <text x={XS[i].map((v) => v.toFixed(2)).join(" ")} y={l.base} fontFamily={SANS} fontWeight={500} fontSize={FS} fill={fill} stroke={stroke} strokeWidth={STROKE * 2} strokeLinejoin="miter">
          {l.word}
        </text>
      </g>
    ))}
  </>
);

export const Open: React.FC = () => {
  const f = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const g = tall ? GEO.tall : GEO.wide;
  const { W, H, LINES, CAP, STROKE, ORIGIN_X, ORIGIN_Y, STEM_HALF, STEM_UP, STEM_DOWN, COVER_W, COVER_H, COVER_LEFT, COVER_TOP, S0, DRIFT_FROM, DRIFT_TO, DRIFT_TOP, MARK_FS } = g;
  const MARK_H = (0.698 * MARK_FS * 64) / 36; // the monogram, sized so its letters are as tall as the word's capitals

  // In: each line wipes down from its cap line, the pair settles 1.04 -> 1.
  const intro = ramp(f, 0, IN_END, EASE.out);
  // Frame 0 is never blank paper: the lockup and the first line are already arriving on it.
  const wipe = [ramp(f, -4, 9, EASE.out), ramp(f, -2, 11, EASE.out)];
  const introS = 1.04 - 0.04 * intro;

  // Breath, then the rush: log-space t^1.8, so every frame multiplies the scale by more than the last.
  const breath = ramp(f, BREATH0, BREATH0 + BREATH_LEN, swift);
  const rush = Math.pow(interpolate(f, [RUSH0, LAST], [0, 1], CLAMP), 1.8);
  // The hold is a slow dolly-in about the frame's centre: the letters grow 5.5%, the subline a
  // little more and the lockup above a little less, so the three slide against each other.
  const dollyT = ramp(f, 0, RUSH0, dollyEase);
  const dolly = 1 + DOLLY * dollyT;
  const ox = about(ORIGIN_X, W / 2, dolly);
  const oy = about(ORIGIN_Y, H / 2, dolly);
  const s0 = introS * dolly * (1 - 0.035 * breath);
  const maskS = s0 * Math.pow(MAX_S / s0, rush);
  const cdx = (W / 2 - ox) * rush;
  const cdy = (H / 2 - oy) * rush;
  const maskT = `translate(${(cdx + ox).toFixed(3)} ${(cdy + oy).toFixed(3)}) scale(${maskS.toFixed(5)}) translate(${-ORIGIN_X} ${-ORIGIN_Y})`;

  // The capture: drift, then land on the cover pose (expo-out from the start of the rush, exact on the last frame).
  const drift = ramp(f, -6, RUSH0 + 10, driftEase);
  const land = ramp(f, RUSH0, LAST, EASE.out);
  const scale = mix(S0, 1, land);
  const left = mix(mix(DRIFT_FROM, DRIFT_TO, drift), COVER_LEFT, land);
  const top = mix(DRIFT_TOP, COVER_TOP, land);

  const rim = (1 - interpolate(rush, [0, 0.25], [0, 1], CLAMP)) * intro;
  const eyebrow = ramp(f, -8, 8, EASE.out);
  const sub = ramp(f, 1, 13, EASE.out);
  const out = 1 - ramp(f, BREATH0, BREATH0 + 10, EASE.in);
  // The paper is gone for good once the stem's opening contains the frame (its box only grows).
  const sx = ox + cdx, sy = oy + cdy;
  const covered = sx - STEM_HALF * maskS <= 0 && sx + STEM_HALF * maskS >= W && sy - STEM_UP * maskS <= 0 && sy + STEM_DOWN * maskS >= H;
  const paper = f < LAST && !covered;
  const markK = 1 + DOLLY * 0.55 * dollyT;
  const subK = 1 + DOLLY * 1.25 * dollyT;

  return (
    <AbsoluteFill style={{ background: "#0f1014", overflow: "hidden" }}>
      <Img src={staticFile(CH.file)} style={{ position: "absolute", left, top, width: COVER_W * scale, height: COVER_H * scale, display: "block", objectFit: "cover" }} />

      {paper && (
        <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} style={{ position: "absolute", inset: 0 }}>
          <defs>
            {LINES.map((l, i) => (
              <clipPath key={i} id={`open-wipe-${i}`}>
                <rect x={0} y={l.base - CAP - STROKE - 4} width={W} height={(CAP + 2 * STROKE + 8) * wipe[i]} />
              </clipPath>
            ))}
            <mask id="open-hole" maskUnits="userSpaceOnUse" x={0} y={0} width={W} height={H}>
              <rect width={W} height={H} fill="#fff" />
              <g transform={maskT}>
                <Letters g={g} fill="#000" stroke="#000" wipe={wipe} />
              </g>
            </mask>
            <filter id="open-soft" x="-5%" y="-5%" width="110%" height="110%">
              <feGaussianBlur stdDeviation={9} />
            </filter>
            <linearGradient id="open-paper" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" stopColor="#fdfdfe" />
              <stop offset="0.52" stopColor={C.dayPaper} />
              <stop offset="1" stopColor="#ececef" />
            </linearGradient>
            <radialGradient id="open-key" cx="0.42" cy="0.1" r="0.62">
              <stop offset="0" stopColor="#fff" stopOpacity={0.95} />
              <stop offset="1" stopColor="#fff" stopOpacity={0} />
            </radialGradient>
            <radialGradient id="open-vig" cx="0.5" cy="0.48" r="0.78">
              <stop offset="0.5" stopColor="#1a1b20" stopOpacity={0} />
              <stop offset="1" stopColor="#1a1b20" stopOpacity={0.2} />
            </radialGradient>
          </defs>
          {/* The paper's shadow falling into the window: the letters read as cut through the sheet. */}
          {rim > 0.01 && (
            <g filter="url(#open-soft)" opacity={0.62 * rim} transform="translate(0 9)">
              <rect width={W} height={H} fill="#000" mask="url(#open-hole)" />
            </g>
          )}
          <g mask="url(#open-hole)">
            <rect width={W} height={H} fill="url(#open-paper)" />
            <rect width={W} height={H} fill="url(#open-key)" />
            <rect width={W} height={H} fill="url(#open-vig)" />
          </g>
        </svg>
      )}

      {out > 0 && (
        <>
          <div style={{ position: "absolute", top: about(g.MARK_TOP, H / 2, markK) - 6 * dollyT, width: "100%", display: "flex", justifyContent: "center", opacity: eyebrow * out, transform: `translateY(${((1 - eyebrow) * 10).toFixed(2)}px)` }}>
            <div style={{ display: "flex", alignItems: "flex-start", gap: 18 * markK }}>
              <Logo height={MARK_H * markK} ink={C.dayInk} cursor={C.cursorDay} />
              {/* Cap height and baseline of the word match the monogram's letters (36 and 50 of its 64). */}
              <div style={{ fontFamily: SANS, fontWeight: 500, fontSize: MARK_FS * markK, lineHeight: 1, letterSpacing: "-0.01em", color: C.dayInk, marginTop: ((MARK_H * 50) / 64 - 0.875 * MARK_FS) * markK }}>{NAME}</div>
            </div>
          </div>
          <div
            style={{
              position: "absolute", top: about(LINES[1].base + g.SUB_GAP, H / 2, subK) + 8 * dollyT, width: "100%", textAlign: "center", fontFamily: SANS, fontWeight: 500, fontSize: g.SUB_FS * subK, lineHeight: 1.1,
              letterSpacing: "-0.015em", color: C.dayInk, opacity: sub * out, transform: `translateY(${((1 - sub) * 16).toFixed(2)}px)`,
            }}
          >
            {tall ? (
              <>
                {HEAD.slice(0, HEAD.indexOf(" on "))}
                <br />
                {HEAD.slice(HEAD.indexOf(" on ") + 1)}
              </>
            ) : (
              HEAD
            )}
          </div>
        </>
      )}
    </AbsoluteFill>
  );
};
