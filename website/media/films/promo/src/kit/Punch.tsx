// Punch: a slab held wide beside a line of type, then a six-frame crash zoom to the part of the
// capture that matters, landing on a beat; a hold in the close-up with drift while the capture
// changes state (a tap, an answer), and an eased pull back. From the promo's `adds` (the whip-pan
// brake and the crash-zoom-punch card): exponential brake, ease-in push with time-sampled blur,
// a damped rebound, a soft flash on the hit.
import React from "react";
import { AbsoluteFill, useCurrentFrame, useVideoConfig } from "remotion";
import { C, EASE, Stage, clamp01, mix, ramp } from "../lib/look";
import { cap, Slab, slabH, slabScreen, type SlabDef } from "./captures";
import { local, shotFrames, type Text } from "./grid";
import { SayLines, sayText, type Say } from "./type";

export interface PunchSpec {
  kind: "punch";
  beats: [number, number];
  slab: SlabDef;
  /** The beat the crash zoom lands on. */
  hit: number;
  /** The close-up's subject, as fractions of the capture: left, top, width, height. */
  region: { x: number; y: number; w: number; h: number };
  /** A finger on the capture (fractions of it), `after` frames past the hit. */
  tap?: { x: number; y: number; after: number };
  /** The line beside the wide hold, and the one beside the close-up. */
  wide: Say;
  close: Say;
  /** "whip": the slab brakes in from a whip-pan (after a shot that exits "whip"). */
  enter?: "cut" | "whip";
  /** More cues for the capture's time map and for sounds, as frames of the shot (e.g. `arrives`: the question card appears). */
  events?: Record<string, number>;
}

const plan = (spec: PunchSpec) => {
  const end = shotFrames(spec.beats);
  const hit = local(spec.beats, spec.hit);
  return { end, hit, push: hit - 6, wind: hit - 16, tap: spec.tap ? hit + spec.tap.after : undefined, pull: end - 42 };
};
/** `punchStart`, `punch` (on the beat), `tap`, `pullBack`, and the spec's own events. */
export const punchCues = (spec: PunchSpec): Record<string, number> => {
  const p = plan(spec);
  return { enter: 0, punchStart: p.push, punch: p.hit, ...(p.tap === undefined ? {} : { tap: p.tap }), pullBack: p.pull, ...spec.events };
};
export const punchTexts = (spec: PunchSpec): Text[] => [
  { text: sayText(spec.wide), beats: [spec.beats[0] + 1, spec.hit - 0.4] },
  { text: sayText(spec.close), beats: [spec.hit + 0.3, spec.beats[1] - 0.5] },
];

const lin = (f: number, a: number, b: number) => clamp01((f - a) / (b - a));
const BRAKE_D = 1500;
const brake = (f: number) => BRAKE_D * Math.exp(-Math.max(-1, f) / 3.6);
const SHUTTER = 0.42;

/** The geometry for one frame shape: the slab is laid out at the size of the punch's peak and only scaled down from it. */
const scene = (spec: PunchSpec, tall: boolean) => {
  const c = cap(spec.slab.cap);
  const portrait = spec.slab.frame === "phone" || spec.slab.frame === "page";
  // The close-up: the region inside a box of the frame, never showing the capture above its own pixels.
  const box = tall ? { w: 1090, h: 1150, x: 540, y: 1320 } : { w: 1000, h: 880, x: 592, y: 540 };
  const rows = spec.slab.crop?.h ?? c.h;
  const top = spec.slab.crop?.top ?? 0;
  const restW = Math.min(box.w / spec.region.w, box.h / ((spec.region.h * c.h) / c.w), c.w * 0.95); // the capture's width on screen at rest in the close-up
  const PEAK = 1.05;
  const probe = slabScreen(spec.slab, 1000);
  const LW = Math.round((restW * PEAK * 1000) / probe.w); // slab width laid out
  const LH = slabH(spec.slab, LW);
  const scr = slabScreen(spec.slab, LW);
  const target = { x: scr.left + (spec.region.x + spec.region.w / 2) * scr.w, y: scr.top + ((spec.region.y + spec.region.h / 2) * c.h - top) * scr.k };
  const rest = 1 / PEAK;
  // The wide hold: the whole slab, beside the line (wide frame) or under it (tall).
  const fit = tall ? { w: 960, h: portrait ? 1413 : 1100 } : { w: portrait ? 700 : 860, h: 940 };
  const zWide = Math.min(fit.w / LW, fit.h / LH);
  const wide = tall ? { x: 556, y: portrait ? 1130 : 1080 } : { x: portrait ? 622 : 500, y: 548 };
  const zEnd = zWide * 1.06;
  const last = tall ? { x: 540, y: wide.y } : { x: portrait ? 930 : 960, y: 545 };
  const textX = tall ? 0 : Math.max(900, wide.x + (LW * zWide * 1.1) / 2 + 60);
  return { tall, portrait, LW, LH, scr, target, centre: { x: LW / 2, y: LH / 2 }, rest, peak: 1, zWide, zEnd, wide, close: { x: box.x, y: box.y }, last, slide: tall ? 20 : 64, driftX: tall ? 0 : 30, textX, rows };
};
type Scene = ReturnType<typeof scene>;

/** The camera as the slab's scale, the screen position of the target, and the slab's turn. */
const camAt = (sc: Scene, p: ReturnType<typeof plan>, whipIn: boolean, f: number) => {
  const wind = ramp(f, p.wind, p.push, EASE.inOut);
  // The wide is one arc: the slab turns toward the camera, comes closer and slides, all on one curve.
  const arc = EASE.inOut(lin(f, -34, p.push + 26));
  const z0 = sc.zWide * mix(0.985, 1.115, arc) * mix(1, 0.965, wind);
  const rot0 = mix(21, 4, arc) + 1.2 * wind;
  const wx = sc.wide.x - sc.slide * arc + (whipIn ? brake(f) : 0);
  const wy = sc.wide.y + (sc.target.y - sc.centre.y) * z0;
  const wxT = wx + (sc.target.x - sc.centre.x) * z0;
  if (f < p.push) return { zoom: z0, sx: wxT, sy: wy, rot: rot0, k: 0 };
  if (f < p.hit) {
    const t = ramp(f, p.push, p.hit, EASE.in);
    return { zoom: Math.exp(mix(Math.log(z0), Math.log(sc.peak), t)), sx: mix(wxT, sc.close.x, t), sy: mix(wy, sc.close.y, t), rot: mix(rot0, 3.2, t), k: t };
  }
  const t = f - p.hit;
  const drift = lin(f, p.hit + 8, p.end);
  const zc = (sc.rest + (sc.peak - sc.rest) * Math.exp(-t / 2.2) * Math.cos((Math.PI * t) / 5.2)) * (1 + 0.09 * drift);
  const q = ramp(f, p.pull, p.pull + 50, EASE.inOut);
  const zoom = Math.exp(mix(Math.log(zc), Math.log(sc.zEnd), q));
  const w = q === 0 ? 0 : (zoom - zc) / (sc.zEnd - zc);
  return {
    zoom,
    sx: mix(sc.close.x - sc.driftX * drift, sc.last.x + (sc.target.x - sc.centre.x) * sc.zEnd, w),
    sy: mix(sc.close.y, sc.last.y + (sc.target.y - sc.centre.y) * sc.zEnd, w),
    rot: mix(mix(5, -1.5, drift), -6, q),
    k: 1 - w,
  };
};

const World: React.FC<{ spec: PunchSpec; sc: Scene; p: ReturnType<typeof plan>; f: number; frame: number; at: number }> = ({ spec, sc, p, f, frame, at }) => {
  const { zoom, sx, sy, rot } = camAt(sc, p, spec.enter === "whip", f);
  const tap = p.tap ?? -100;
  const press = ramp(frame, tap - 3, tap + 1, EASE.out);
  const ring = ramp(frame, tap, tap + 16, EASE.out);
  const R = Math.round(sc.scr.w * 0.039);
  const edge = `inset 0 0 0 ${(1.8 / zoom).toFixed(2)}px #6a6a70, inset 0 ${(2.5 / zoom).toFixed(2)}px ${(3 / zoom).toFixed(2)}px rgba(255,255,255,0.45), 0 90px 240px -60px rgba(0,0,0,0.8), 0 20px 60px rgba(0,0,0,0.45)`;
  return (
    <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
      <div
        style={{
          position: "absolute", left: 0, top: 0, width: sc.LW, height: sc.LH, transformOrigin: `${sc.target.x}px ${sc.target.y}px`,
          transform: `translate(${(sx - sc.target.x).toFixed(2)}px, ${(sy - sc.target.y).toFixed(2)}px) rotateY(${rot.toFixed(3)}deg) scale(${zoom.toFixed(5)})`,
        }}
      >
        <Slab def={spec.slab} w={sc.LW} at={at} shadow={false} style={sc.portrait ? { boxShadow: edge } : { boxShadow: `0 0 0 ${(1.5 / zoom).toFixed(2)}px ${C.rule2}, 0 90px 240px -60px rgba(0,0,0,0.8), 0 20px 60px rgba(0,0,0,0.45)` }}>
          {spec.tap && frame >= tap - 3 && frame < tap + 16 && (
            <div style={{ position: "absolute", left: `${spec.tap.x * 100}%`, top: `${spec.tap.y * 100}%`, width: 0, height: 0 }}>
              <div style={{ position: "absolute", left: -R, top: -R, width: 2 * R, height: 2 * R, borderRadius: R, background: `rgba(238,238,239,${(0.2 * press * (1 - ring)).toFixed(3)})`, transform: `scale(${mix(1.25, 1, press).toFixed(3)})` }} />
              <div style={{ position: "absolute", left: -R, top: -R, width: 2 * R, height: 2 * R, borderRadius: R, boxShadow: `0 0 0 2px rgba(238,238,239,${(0.55 * (1 - ring) * (frame >= tap ? 1 : 0)).toFixed(3)})`, transform: `scale(${mix(1, 1.9, ring).toFixed(3)})` }} />
            </div>
          )}
        </Slab>
      </div>
    </AbsoluteFill>
  );
};

export const Punch: React.FC<{ spec: PunchSpec }> = ({ spec }) => {
  const frame = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const sc = React.useMemo(() => scene(spec, tall), [spec, tall]);
  const p = React.useMemo(() => plan(spec), [spec]);
  const cues = React.useMemo(() => punchCues(spec), [spec]);
  const whipIn = spec.enter === "whip";
  const cam = camAt(sc, p, whipIn, frame);
  const wideK = 1 - cam.k;
  const at = spec.slab.at?.(frame, cues) ?? 0;

  // Brake: directional blur from the pan's own speed, only while it is fast.
  const v = whipIn ? brake(frame - 0.5) - brake(frame + 0.5) : 0;
  const sd = Math.min(64, v * 0.085);
  // Punch: time-sampled blur over the six frames only; the rebound stays sharp.
  const edgeAt = (f: number) => {
    const a = camAt(sc, p, whipIn, f), b = camAt(sc, p, whipIn, f - SHUTTER);
    return Math.abs(a.zoom - b.zoom) * 1500 + Math.hypot(a.sx - b.sx, a.sy - b.sy) + Math.abs(a.rot - b.rot) * 20;
  };
  const edge = frame > p.push && frame <= p.hit ? edgeAt(frame) : 0;
  const n = edge > 0 ? Math.max(1, Math.min(44, Math.ceil(edge / 6))) : 1;
  const smear = n > 1 ? Math.min(12, (edge / n) * 0.9 * clamp01((edge - 60) / 200)) : 0;
  const flash = frame >= p.hit ? Math.exp(-(frame - p.hit) / 3) : 0;

  const [wideText, closeText] = punchTexts(spec);
  const wideAt = { from: local(spec.beats, wideText.beats[0]), to: local(spec.beats, wideText.beats[1]) };
  const closeTo = local(spec.beats, closeText.beats[1]);
  const footX = cam.sx - (sc.target.x - sc.centre.x) * cam.zoom;
  const footY = cam.sy + (sc.LH - sc.target.y) * cam.zoom;
  const footW = sc.LW * cam.zoom * 1.5;
  const pull = ramp(frame, p.pull, p.pull + 50, EASE.inOut);
  const closeX = tall ? 0 : sc.close.x + (sc.scr.w * sc.rest * Math.max(spec.region.w, 0.5)) / 2 + 104;

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      <Stage cx={tall ? 0.5 : mix(0.7, 0.33, wideK)} cy={tall ? mix(0.66, 0.56, wideK) : mix(0.46, 0.42, wideK)} />
      <div style={{ position: "absolute", left: footX - footW / 2, top: footY - 10, width: footW, height: 64, opacity: wideK * ramp(frame, 2, 12), borderRadius: "50%", background: "radial-gradient(closest-side, rgba(0,0,0,0.9), rgba(0,0,0,0))", filter: "blur(8px)" }} />

      {/* The wide's line, standing in the slab's space: beside it, or in the band above it in the tall frame. */}
      {frame >= wideAt.from - 1 && frame <= wideAt.to && (
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div
            style={{
              position: "absolute", ...(tall ? { left: 0, width, top: 76, transformOrigin: "50% 50%" } : { left: sc.textX, top: 0, bottom: 0, display: "flex", flexDirection: "column", justifyContent: "center", transformOrigin: "0 50%" }),
              transform: `translateX(${(-14 * lin(frame, wideAt.from, wideAt.to)).toFixed(2)}px) rotateY(${(-cam.rot * 0.5).toFixed(3)}deg)`,
            }}
          >
            <SayLines say={spec.wide} frame={frame} from={wideAt.from} to={wideAt.to} size={tall ? 78 : 92} subSize={tall ? 56 : 64} centre={tall} gap={tall ? 20 : 30} />
          </div>
        </AbsoluteFill>
      )}

      {sd >= 0.35 && (
        <svg width={0} height={0} style={{ position: "absolute" }} aria-hidden>
          <filter id="kit-punch-brake" x="-20%" y="-20%" width="140%" height="140%" colorInterpolationFilters="sRGB">
            <feGaussianBlur stdDeviation={`${sd.toFixed(2)} 0`} />
          </filter>
        </svg>
      )}
      <AbsoluteFill style={{ filter: sd >= 0.35 ? "url(#kit-punch-brake)" : undefined }}>
        {n > 1 ? (
          Array.from({ length: n }, (_, i) => (
            <AbsoluteFill key={i} style={{ opacity: 1 / (i + 1), filter: smear > 0.3 ? `blur(${smear.toFixed(2)}px)` : undefined }}>
              <World spec={spec} sc={sc} p={p} f={frame - (SHUTTER * i) / (n - 1)} frame={frame} at={at} />
            </AbsoluteFill>
          ))
        ) : (
          <World spec={spec} sc={sc} p={p} f={frame} frame={frame} at={at} />
        )}
      </AbsoluteFill>

      {flash > 0.01 && <div style={{ position: "absolute", inset: 0, mixBlendMode: "screen", background: `radial-gradient(ellipse ${tall ? "90% 50% at 50% 68%" : "60% 70% at 30% 50%"}, rgba(238,238,239,${(0.1 * flash).toFixed(3)}), rgba(238,238,239,0) 80%)` }} />}

      {/* The close-up's line: beside the subject, or on a plate over the top of the frame in the tall one. */}
      {tall && frame >= p.hit && frame <= closeTo && (
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div style={{ position: "absolute", left: 0, width, top: 56, display: "flex", justifyContent: "center", transformOrigin: "50% 50%", transform: `rotateY(${(-cam.rot * 2).toFixed(3)}deg)`, opacity: 1 - ramp(frame, closeTo - 8, closeTo, EASE.inOut) }}>
            <div style={{ padding: "18px 40px 24px", borderRadius: 8, background: `rgba(11,11,13,${(0.9 * ramp(frame, p.hit, p.hit + 8)).toFixed(3)})`, boxShadow: `0 0 0 1px rgba(255,255,255,${(0.08 * ramp(frame, p.hit, p.hit + 8)).toFixed(3)})` }}>
              <SayLines say={spec.close} frame={frame} from={p.hit} to={closeTo + 9} step={2} size={72} subSize={56} centre gap={16} />
            </div>
          </div>
        </AbsoluteFill>
      )}
      {!tall && frame >= p.hit && frame <= closeTo && (
        <AbsoluteFill style={{ perspective: 2000, perspectiveOrigin: "50% 50%" }}>
          <div style={{ position: "absolute", left: closeX, top: 0, bottom: 0, display: "flex", flexDirection: "column", justifyContent: "center", transformOrigin: "0 50%", transform: `translateX(${(70 * pull - 16 * lin(frame, p.hit, p.pull)).toFixed(2)}px) rotateY(${(-cam.rot * 2).toFixed(3)}deg)` }}>
            <SayLines say={spec.close} frame={frame} from={p.hit} to={closeTo} step={2} size={86} subSize={64} gap={28} />
          </div>
        </AbsoluteFill>
      )}
    </AbsoluteFill>
  );
};
