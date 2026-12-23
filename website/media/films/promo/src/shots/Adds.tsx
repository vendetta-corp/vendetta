//! adds: the phone brakes in from the whip-pan with the agent's question arriving on it, holds wide
//! beside the selling point, and on beat 28 a six-frame crash zoom lands on the answer options,
//! where "Redis" is tapped. Motion from shot-transitions (whip-brake) and crash-zoom-punch (rebound).
import React from "react";
import { AbsoluteFill, useCurrentFrame, useVideoConfig } from "remotion";
import { Clip, Phone, phoneH } from "../lib/Devices";
import { C, EASE, SANS, Stage, clamp01, mix, ramp } from "../lib/look";
import { FPS, TEXT, dur, localBeat, textSpan } from "../timeline";

const END = dur("adds");
const HIT = localBeat("adds", 32); // the punch lands on the beat
const PUSH = HIT - 6;
const WIND = PUSH - 10;
const TAP = HIT + 28; // finger down; the capture answers two frames later
const ANSWERED = TAP + 2;
const REPLIED = ANSWERED + 20; // the agent's reply: the capture's wait before it is cut
const ASKED = 14; // the question card arrives in the wide
const PULL = END - 42;

export const ADDS_CUES: Record<string, number> = {
  brakeIn: 0,
  questionArrives: ASKED,
  punchStart: PUSH,
  punch: HIT,
  tap: TAP,
  pullBack: PULL,
};

// The phone is laid out at the size of the punch's peak and only ever scaled down from it.
const PW = 1225;
const PAD = Math.round(PW * 0.02);
const SW = PW - 2 * PAD;
const K = SW / 1206; // capture px -> phone px
const PH = phoneH(PW);
const CENTRE = { x: PW / 2, y: PH / 2 };
/** The middle of the question card in the capture, as phone px. */
const TARGET = { x: PAD + 603 * K, y: PAD + 1640 * K };
const TAP_AT = { x: 236 * K, y: 1458 * K }; // the "Redis" row, inside the screen

const REST = 1000 / SW; // the screen 1000 px wide in the close-up: under the capture's 1206
const Z_WIDE = 940 / PH;
/** The camera's poses for a frame: the wide hold, the close-up, the last frame. */
interface Pose { rest: number; peak: number; zWide: number; zEnd: number; wide: { x: number; y: number }; close: { x: number; y: number }; last: { x: number; y: number }; slide: number; driftX: number; driftZ: number }
const POSE: Pose = { rest: REST, peak: REST * 1.05, zWide: Z_WIDE, zEnd: 1000 / PH, wide: { x: 622, y: 548 }, close: { x: 592, y: 540 }, last: { x: 930, y: 545 }, slide: 64, driftX: 60, driftZ: 0.14 };
// The tall frame: the phone stands centred under the caption's band, and the close-up puts the
// question card across the frame's width (the screen 960 px wide, 1075 at the end of its drift).
const REST_T = 960 / SW;
const POSE_T: Pose = { rest: REST_T, peak: REST_T * 1.05, zWide: 1380 / PH, zEnd: 1480 / PH, wide: { x: 556, y: 1150 }, close: { x: 540, y: 1320 }, last: { x: 540, y: 1150 }, slide: 20, driftX: 24, driftZ: 0.12 };

// The brake: what is left of the pan decays exponentially, so speed never rises again.
const BRAKE_D = 1500;
const BRAKE_TAU = 3.6;
const brake = (f: number) => BRAKE_D * Math.exp(-Math.max(-1, f) / BRAKE_TAU);
const lin = (f: number, a: number, b: number) => clamp01((f - a) / (b - a));

/** The camera as the phone's scale, the screen position of TARGET, and the phone's turn. */
const camAt = (f: number, P: Pose = POSE) => {
  const { rest: REST, peak: PEAK, zWide: Z_WIDE, zEnd: Z_END, wide: WIDE, close: CLOSE, last: LAST } = P;
  const wind = ramp(f, WIND, PUSH, EASE.inOut);
  // The wide is one arc: the phone turns toward the camera, comes closer and slides, all on one curve.
  const arc = EASE.inOut(lin(f, -34, PUSH + 26));
  const z0 = Z_WIDE * mix(0.985, 1.115, arc) * mix(1, 0.965, wind);
  const rot0 = mix(21, 4, arc) + 1.2 * wind;
  const wx = WIDE.x - P.slide * arc + brake(f);
  const wy = WIDE.y + (TARGET.y - CENTRE.y) * z0;
  if (f < PUSH) return { zoom: z0, sx: wx, sy: wy, rot: rot0, k: 0 };
  if (f < HIT) {
    const p = ramp(f, PUSH, HIT, EASE.in);
    return { zoom: Math.exp(mix(Math.log(z0), Math.log(PEAK), p)), sx: mix(wx, CLOSE.x, p), sy: mix(wy, CLOSE.y, p), rot: mix(rot0, 3.2, p), k: p };
  }
  const t = f - HIT;
  // The close-up never rests: it keeps coming closer and sliding, fastest just after the punch.
  const drift = 1 - Math.pow(1 - lin(f, HIT + 2, END), 1.6);
  const zc = (REST + (PEAK - REST) * Math.exp(-t / 2.2) * Math.cos((Math.PI * t) / 5.2)) * (1 + P.driftZ * drift);
  const q = ramp(f, PULL, PULL + 50, EASE.inOut);
  const zoom = Math.exp(mix(Math.log(zc), Math.log(Z_END), q));
  const w = q === 0 ? 0 : (zoom - zc) / (Z_END - zc);
  return {
    zoom,
    sx: mix(CLOSE.x - P.driftX * drift, LAST.x, w),
    sy: mix(CLOSE.y, LAST.y + (TARGET.y - CENTRE.y) * Z_END, w),
    rot: mix(mix(5, -1.5, drift), -6, q),
    k: 1 - w,
  };
};

/**
 * The capture's frame for a frame of the shot, at real speed, with the waits between its states cut.
 * The capture cross-dissolves between its states (frames 69-75, 201-206, 249-254); each dissolve is
 * jumped in one frame so no two states blend.
 */
const clipFrame = (f: number) => {
  if (f < PUSH - 12) return f < ASKED ? 68 - (ASKED - 1 - f) : Math.min(76 + (f - ASKED), 150);
  if (f < ANSWERED) return 200 - (ANSWERED - 1 - f);
  if (f < REPLIED) return 207 + (f - ANSWERED);
  return 256 + (f - REPLIED);
};
const clipAt = (f: number) => clipFrame(f) / FPS;

const World: React.FC<{ f: number; frame: number; pose: Pose }> = ({ f, frame, pose }) => {
  const { zoom, sx, sy, rot } = camAt(f, pose);
  const press = ramp(frame, TAP - 3, TAP + 1, EASE.out);
  const ring = ramp(frame, TAP, TAP + 16, EASE.out);
  return (
    <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
      <div
        style={{
          position: "absolute", left: 0, top: 0, width: PW, height: PH, transformOrigin: `${TARGET.x}px ${TARGET.y}px`,
          transform: `translate(${(sx - TARGET.x).toFixed(2)}px, ${(sy - TARGET.y).toFixed(2)}px) rotateY(${rot.toFixed(3)}deg) scale(${zoom.toFixed(5)})`,
        }}
      >
        <Phone w={PW} shadow={false} style={{ boxShadow: `inset 0 0 0 ${(1.8 / zoom).toFixed(2)}px #6a6a70, inset 0 ${(2.5 / zoom).toFixed(2)}px ${(3 / zoom).toFixed(2)}px rgba(255,255,255,0.45), 0 90px 240px -60px rgba(0,0,0,0.8), 0 20px 60px rgba(0,0,0,0.45)` }}>
          <div style={{ position: "relative", width: "100%", height: "100%" }}>
            <Clip name="question-arrives" at={clipAt(frame)} />
            {frame >= TAP - 3 && frame < TAP + 16 && (
              <>
                <div style={{ position: "absolute", left: TAP_AT.x - 46, top: TAP_AT.y - 46, width: 92, height: 92, borderRadius: 46, background: `rgba(238,238,239,${(0.2 * press * (1 - ring)).toFixed(3)})`, transform: `scale(${mix(1.25, 1, press).toFixed(3)})` }} />
                <div style={{ position: "absolute", left: TAP_AT.x - 46, top: TAP_AT.y - 46, width: 92, height: 92, borderRadius: 46, boxShadow: `0 0 0 2px rgba(238,238,239,${(0.55 * (1 - ring) * (frame >= TAP ? 1 : 0)).toFixed(3)})`, transform: `scale(${mix(1, 1.9, ring).toFixed(3)})` }} />
              </>
            )}
          </div>
        </Phone>
      </div>
    </AbsoluteFill>
  );
};

/** Lines of type that arrive word by word on the caption's curve. */
const Lines: React.FC<{ lines: string[]; from: number; to: number; step?: number; size: number; color?: string; frame: number; centre?: boolean }> = ({ lines, from, to, step = 2, size, color = C.ink, frame, centre }) => {
  let n = 0;
  const out = 1 - ramp(frame, to - 8, to, EASE.inOut);
  return (
    <div style={{ fontFamily: SANS, fontWeight: 640, fontSize: size, lineHeight: 1.14, letterSpacing: "-0.034em", color, opacity: out, whiteSpace: "nowrap", textAlign: centre ? "center" : undefined }}>
      {lines.map((line, li) => (
        <div key={li}>
          {line.split(" ").map((word, wi) => {
            const t = ramp(frame, from + n * step, from + n * step + 10);
            n++;
            return (
              <span key={wi} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${((1 - t) * 0.38).toFixed(3)}em)`, filter: t < 1 ? `blur(${((1 - t) * 14).toFixed(1)}px)` : undefined }}>
                {word + (centre && wi === line.split(" ").length - 1 ? "" : " ")}
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
};

/** A text of the timeline as lines of the given word counts. */
const cut = (text: string, counts: number[]) => {
  const words = text.split(" ");
  let i = 0;
  return counts.map((c) => words.slice(i, (i += c)).join(" "));
};

const SHUTTER = 0.42;
const edgeAt = (f: number, P: Pose) => {
  const a = camAt(f, P), b = camAt(f - SHUTTER, P);
  return Math.abs(a.zoom - b.zoom) * 1500 + Math.hypot(a.sx - b.sx, a.sy - b.sy) + Math.abs(a.rot - b.rot) * 20;
};

export const Adds: React.FC = () => {
  const frame = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const pose = tall ? POSE_T : POSE;
  const cam = camAt(frame, pose);
  const wide = 1 - cam.k;

  // Brake: directional blur from the pan's own speed, only while it is fast.
  const v = brake(frame - 0.5) - brake(frame + 0.5);
  const sd = Math.min(64, v * 0.085);
  // Punch: time-sampled blur over the six frames only; the rebound stays sharp.
  const edge = frame > PUSH && frame <= HIT ? edgeAt(frame, pose) : 0;
  const n = edge > 0 ? Math.max(1, Math.min(44, Math.ceil(edge / 6))) : 1;
  const smear = n > 1 ? Math.min(12, (edge / n) * 0.9 * clamp01((edge - 60) / 200)) : 0;
  const flash = frame >= HIT ? Math.exp(-(frame - HIT) / 3) : 0;

  const adds = textSpan("adds", "adds");
  const answer = textSpan("adds", "answer");
  const A = cut(TEXT.adds.text, tall ? [2, 3, 5] : [2, 3, 3, 2]);
  const Q = cut(TEXT.answer.text, tall ? [4, 4, 3] : [2, 4, 2, 3]);
  const footX = cam.sx;
  const footY = cam.sy + (PH - TARGET.y) * cam.zoom;
  const pull = ramp(frame, PULL, PULL + 50, EASE.inOut);

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      <Stage cx={tall ? 0.5 : mix(0.7, 0.33, wide)} cy={tall ? mix(0.66, 0.56, wide) : mix(0.46, 0.42, wide)} />
      <div style={{ position: "absolute", left: footX - 330 * (cam.zoom / Z_WIDE), top: footY - 10, width: 660 * (cam.zoom / Z_WIDE), height: 64, opacity: wide * ramp(frame, 2, 12), borderRadius: "50%", background: "radial-gradient(closest-side, rgba(0,0,0,0.9), rgba(0,0,0,0))", filter: "blur(8px)" }} />

      {/* The selling point, standing in the phone's space. */}
      {/* In the tall frame it stands in the band above the phone, turning with it. */}
      {tall && frame >= adds.from - 1 && frame <= adds.to && (
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div style={{ position: "absolute", left: 0, width, top: 76, transformOrigin: "50% 50%", transform: `translateX(${(-10 * lin(frame, adds.from, adds.to)).toFixed(2)}px) rotateY(${(-cam.rot * 0.5).toFixed(3)}deg)` }}>
            <Lines centre frame={frame} lines={A.slice(0, 2)} from={adds.from} to={adds.to} size={78} />
            <div style={{ height: 20 }} />
            <Lines centre frame={frame} lines={A.slice(2)} from={adds.from + 8} to={adds.to} size={56} color={C.ink2} />
          </div>
        </AbsoluteFill>
      )}
      {!tall && frame >= adds.from - 1 && frame <= adds.to && (
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div style={{ position: "absolute", left: 900, top: 356, transformOrigin: "0 50%", transform: `translateX(${(-14 * lin(frame, adds.from, adds.to)).toFixed(2)}px) rotateY(${(-cam.rot * 0.5).toFixed(3)}deg)` }}>
            <Lines frame={frame} lines={A.slice(0, 2)} from={adds.from} to={adds.to} size={92} />
            <div style={{ height: 30 }} />
            <Lines frame={frame} lines={A.slice(2)} from={adds.from + 8} to={adds.to} size={64} color={C.ink2} />
          </div>
        </AbsoluteFill>
      )}

      {sd >= 0.35 && (
        <svg width={0} height={0} style={{ position: "absolute" }} aria-hidden>
          <filter id="adds-brake" x="-20%" y="-20%" width="140%" height="140%" colorInterpolationFilters="sRGB">
            <feGaussianBlur stdDeviation={`${sd.toFixed(2)} 0`} />
          </filter>
        </svg>
      )}
      <AbsoluteFill style={{ filter: sd >= 0.35 ? "url(#adds-brake)" : undefined }}>
        {n > 1 ? (
          Array.from({ length: n }, (_, i) => (
            <AbsoluteFill key={i} style={{ opacity: 1 / (i + 1), filter: smear > 0.3 ? `blur(${smear.toFixed(2)}px)` : undefined }}>
              <World f={frame - (SHUTTER * i) / (n - 1)} frame={frame} pose={pose} />
            </AbsoluteFill>
          ))
        ) : (
          <World f={frame} frame={frame} pose={pose} />
        )}
      </AbsoluteFill>

      {flash > 0.01 && <div style={{ position: "absolute", inset: 0, mixBlendMode: "screen", background: `radial-gradient(ellipse ${tall ? "90% 50% at 50% 68%" : "60% 70% at 30% 50%"}, rgba(238,238,239,${(0.1 * flash).toFixed(3)}), rgba(238,238,239,0) 80%)` }} />}

      {/* The proof's line, standing beside the card in the phone's space. */}
      {/* In the tall frame the card takes the width, so the line stands in a band over the conversation's header. */}
      {tall && frame >= HIT && frame <= answer.to && (
        <AbsoluteFill style={{ opacity: 1 - ramp(frame, answer.to - 8, answer.to, EASE.inOut) }}>
          <div style={{ position: "absolute", left: 0, right: 0, top: 0, height: 400, opacity: ramp(frame, HIT, HIT + 8), background: "linear-gradient(to bottom, rgb(11,11,13) 0, rgb(11,11,13) 318px, rgba(11,11,13,0) 400px)" }} />
          <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
            <div style={{ position: "absolute", left: 0, width, top: 52, transformOrigin: "50% 50%", transform: `rotateY(${(-cam.rot * 2).toFixed(3)}deg)` }}>
              <Lines centre frame={frame} lines={Q.slice(0, 2)} from={HIT} to={answer.to + 9} step={2} size={72} />
              <div style={{ height: 16 }} />
              <Lines centre frame={frame} lines={Q.slice(2)} from={HIT + 10} step={2} to={answer.to + 9} size={56} color={C.ink2} />
            </div>
          </AbsoluteFill>
        </AbsoluteFill>
      )}
      {!tall && frame >= HIT && frame <= answer.to && (
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div style={{ position: "absolute", left: 1196, top: 318, transformOrigin: "0 50%", transform: `translateX(${(70 * pull - 16 * lin(frame, answer.from, PULL)).toFixed(2)}px) rotateY(${(-cam.rot * 2).toFixed(3)}deg)` }}>
            <Lines frame={frame} lines={Q.slice(0, 3)} from={HIT} to={answer.to} step={2} size={86} />
            <div style={{ height: 28 }} />
            <Lines frame={frame} lines={Q.slice(3)} from={HIT + 10} step={2} to={answer.to} size={64} color={C.ink2} />
          </div>
        </AbsoluteFill>
      )}
    </AbsoluteFill>
  );
};
