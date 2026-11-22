// Fly: device slabs standing in one lit dark space and a camera that rests on one, then flies to
// the next with a pull-out on the way. From the promo's `left` (the terminal-3d card): poses and
// the camera as their inverse, a side view of 8-10 degrees at every stop, 30-frame flights on an
// asymmetric in-out with a sine pull-out, depth of field by distance from the stop, blur by
// screen speed, a floor grid in the same projection. A rest is a slow push and orbit, never still.
import React from "react";
import { AbsoluteFill, Easing, useCurrentFrame, useVideoConfig } from "remotion";
import { C, Stage, Vignette, clamp01, mix, ramp } from "../lib/look";
import { Caption } from "../lib/Caption";
import { cap, Slab, slabH, type SlabDef } from "./captures";
import { local, localSpan, shotFrames, type Text } from "./grid";
import { SayLines, SpeedBlur, sayText, type Say } from "./type";

export interface FlyStation {
  slab: SlabDef;
  /** The slab's width on screen while the camera rests on it: in the wide frame, and in the tall one. */
  w: number;
  tallW: number;
  /** Tall frame, for a slab wider than the frame: where along it the camera aims (-0.5 its left edge, 0.5 its right) and how far it travels during the rest. */
  tallAim?: number;
  tallPan?: number;
  /** Pixels the slab stands above the frame's centre (room for the caption). Defaults: 70 wide, 120 tall. */
  lift?: number;
  tallLift?: number;
  caption?: Text;
  /** Content that arrives while the camera rests: rows of the capture (its pixels) stay covered with `bg` until `after` frames past the landing. */
  cover?: { bg: string; rows: { y: number; h: number; after: number }[] };
}
export interface FlySpec {
  kind: "fly";
  beats: [number, number];
  stations: FlyStation[];
  /** The beat each flight lands on: one per station after the first. */
  land: number[];
  /** "arrive": the film's opening, the camera pushing in on the first slab from further back. "whip": braking in from a whip-pan. */
  enter?: "cut" | "arrive" | "whip";
  /** "whip": the last six frames leave to the right, for the next shot to brake in from. */
  exit?: "cut" | "whip";
  /** The film's title as large type beside the first slab; the camera arrives on the slab as it leaves. Needs enter "arrive". */
  title?: { say: Say; beats: [number, number] };
}

const PERSP = 1800;
const TILT = -4;
const PULL_PEAK = 1250;
const FLIGHT = 30;
const swift = Easing.bezier(0.4, 0, 0.2, 1);
const restEase = Easing.bezier(0.35, 0.1, 0.65, 0.9);
const DEPTH = [-220, 260, -160, 220];
const TURN = [22, -14, 26, -16];
const brake = (f: number) => 1500 * Math.exp(-Math.max(-1, f) / 3.6);

const plan = (spec: FlySpec) => {
  const frames = shotFrames(spec.beats);
  const fly = spec.land.map((b) => [local(spec.beats, b) - FLIGHT, local(spec.beats, b)] as const);
  const whip = spec.exit === "whip" ? frames - 6 : Infinity;
  // The push in starts as the title leaves, so the slab never crosses its words.
  const pushEnd = spec.enter === "arrive" ? (spec.title ? local(spec.beats, spec.title.beats[1]) + 20 : 40) : 0;
  return { frames, fly, whip, pushStart: pushEnd - 34, pushEnd };
};
/** The shot's cues, in its own frames: `land0` is the camera at rest on the first slab, `flightN`/`landN` the flight to station N. */
export const flyCues = (spec: FlySpec): Record<string, number> => {
  const p = plan(spec);
  const cues: Record<string, number> = { enter: 0, land0: p.pushEnd };
  if (spec.enter === "arrive") cues.push = p.pushStart;
  if (spec.title) cues.title = local(spec.beats, spec.title.beats[0]);
  p.fly.forEach(([a, b], i) => {
    cues[`flight${i + 1}`] = a;
    cues[`land${i + 1}`] = b;
  });
  if (spec.exit === "whip") cues.whip = p.whip;
  return cues;
};
export const flyTexts = (spec: FlySpec): Text[] => [...(spec.title ? [{ text: sayText(spec.title.say), beats: spec.title.beats }] : []), ...spec.stations.flatMap((s) => (s.caption ? [s.caption] : []))];

const scene = (spec: FlySpec, tall: boolean) => {
  const p = plan(spec);
  const W = tall ? 1080 : 1920;
  const H = tall ? 1920 : 1080;
  const wins = spec.stations.map((s) => {
    const w = tall ? s.tallW : s.w;
    return { w, h: slabH(s.slab, w) };
  });
  const poses: { x: number; y: number; z: number; ry: number }[] = [];
  wins.forEach((win, i) => {
    const x = i === 0 ? 0 : poses[i - 1].x + (wins[i - 1].w + win.w) / 2 + (tall ? 200 : 120);
    poses.push({ x, y: -win.h / 2 - 70, z: DEPTH[i % 4], ry: TURN[i % 4] });
  });
  const stops = spec.stations.map((s, i) => ({
    view: TURN[i % 4] > 0 ? 9 + (i % 3) * 0.5 : -8,
    aim: tall ? (s.tallAim ?? 0) : 0,
    pan: tall ? (s.tallPan ?? 0) : 0,
    lift: tall ? (s.tallLift ?? 120) : (s.lift ?? 70),
    rest: [i === 0 ? p.pushEnd : p.fly[i - 1][1], i < p.fly.length ? p.fly[i][0] : Math.min(p.frames, p.whip)] as const,
  }));
  return { ...p, tall, W, H, wins, poses, stops };
};
type Scene = ReturnType<typeof scene>;

const camAt = (sc: Scene, spec: FlySpec, f: number) => {
  let s = 0;
  let pull = 0;
  sc.fly.forEach(([a, b], i) => {
    s += ramp(f, a, b, swift);
    const raw = clamp01((f - a) / (b - a));
    pull += Math.sin(Math.PI * Math.pow(raw, 0.85)) * PULL_PEAK * (i % 2 === 0 ? 0.9 : 1.05);
  });
  const at = (i: number) => {
    const st = sc.stops[i];
    const p = sc.poses[i];
    // A rest starts in the landing's tail and runs into the take-off, so its ends are never seen as stops.
    const r = restEase(clamp01((f - st.rest[0] + 12) / (st.rest[1] - st.rest[0] + 24)));
    const ax = (st.aim + st.pan * r) * sc.wins[i].w;
    const turn = (p.ry * Math.PI) / 180;
    return { x: p.x + ax * Math.cos(turn), y: p.y + st.lift, z: p.z - ax * Math.sin(turn), ry: p.ry, view: st.view + (st.view > 0 ? -11 : 11) * (r - 0.5), pull: 300 * (1 - r) };
  };
  const i0 = Math.min(sc.stops.length - 1, Math.floor(s));
  const i1 = Math.min(sc.stops.length - 1, i0 + 1);
  const k = s - i0;
  const a = at(i0), b = at(i1);
  // The opening: from further back and to one side of the slab, a slow creep under the title, then the push in.
  const arrived = spec.enter === "arrive" ? 0.14 * clamp01(f / Math.max(1, sc.pushStart)) + 0.86 * ramp(f, sc.pushStart, sc.pushEnd, swift) : 1;
  const away = 1 - arrived;
  const whipOut = 1000 * Math.pow(clamp01((f - sc.whip) / 6), 2.5);
  const whipIn = spec.enter === "whip" ? brake(f) : 0;
  const view = mix(a.view, b.view, k) + 7 * away;
  return {
    x: mix(a.x, b.x, k) + whipOut - whipIn - (sc.tall ? 0 : 600) * away,
    y: mix(a.y, b.y, k) - (sc.tall ? 560 : 0) * away,
    z: mix(a.z, b.z, k),
    tilt: TILT,
    yaw: view - mix(a.ry, b.ry, k),
    pull: pull + mix(a.pull, b.pull, k) + (sc.tall ? 900 : 900) * away,
    winPos: s,
  };
};
type Cam = ReturnType<typeof camAt>;

// The same chain as the world's CSS transform: translateZ(-pull) rotateX(tilt) rotateY(yaw) translate(-aim).
const project = (cam: Cam, p: [number, number, number]) => {
  const x0 = p[0] - cam.x, y0 = p[1] - cam.y, z0 = p[2] - cam.z;
  const ty = (cam.yaw * Math.PI) / 180, tx = (cam.tilt * Math.PI) / 180;
  const x1 = x0 * Math.cos(ty) + z0 * Math.sin(ty);
  const z1 = -x0 * Math.sin(ty) + z0 * Math.cos(ty);
  return { x: x1, y: y0 * Math.cos(tx) - z1 * Math.sin(tx), z: y0 * Math.sin(tx) + z1 * Math.cos(tx) - cam.pull };
};
const toScreen = ({ W, H }: Scene, q: { x: number; y: number; z: number }) => {
  const k = PERSP / (PERSP - q.z);
  return { x: W / 2 + q.x * k, y: H / 2 + q.y * k, k };
};

/** The floor (y = 0): a grid projected line by line (constant stroke, no shimmer), fading with distance. */
const Floor: React.FC<{ sc: Scene; cam: Cam }> = ({ sc, cam }) => {
  const CELL = 240;
  const west = Math.floor((sc.poses[0].x - 4300) / CELL), east = Math.ceil((sc.poses[sc.poses.length - 1].x + 4300) / CELL);
  const segs: React.ReactNode[] = [];
  const near = PERSP - 120;
  const line = (a: [number, number, number], b: [number, number, number], key: string, n: number) => {
    for (let j = 0; j < n; j++) {
      const pa = project(cam, [mix(a[0], b[0], j / n), 0, mix(a[2], b[2], j / n)]);
      const pb = project(cam, [mix(a[0], b[0], (j + 1) / n), 0, mix(a[2], b[2], (j + 1) / n)]);
      if (pa.z > near || pb.z > near) continue;
      const op = clamp01(1.3 - (PERSP - (pa.z + pb.z) / 2) / 5200);
      if (op < 0.02) continue;
      const sa = toScreen(sc, pa), sb = toScreen(sc, pb);
      if ((sa.x < -200 && sb.x < -200) || (sa.x > sc.W + 200 && sb.x > sc.W + 200)) continue;
      segs.push(<line key={`${key}${j}`} x1={sa.x} y1={sa.y} x2={sb.x} y2={sb.y} strokeOpacity={op * op} />);
    }
  };
  // Only the lines near the camera's aim are drawn: the rest are off the frame or faded out.
  const c0 = Math.max(west, Math.floor((cam.x - 5000) / CELL)), c1 = Math.min(east, Math.ceil((cam.x + 5000) / CELL));
  for (let i = c0; i <= c1; i++) line([i * CELL, 0, -3600], [i * CELL, 0, 2400], `c${i}`, 10);
  for (let j = -15; j <= 10; j++) line([c0 * CELL, 0, j * CELL], [c1 * CELL, 0, j * CELL], `r${j}`, Math.max(10, Math.round((c1 - c0) / 4)));
  return (
    <svg width={sc.W} height={sc.H} style={{ position: "absolute", inset: 0 }}>
      <g stroke="rgba(238,238,239,0.36)" strokeWidth={1.3}>{segs}</g>
    </svg>
  );
};

/** A soft neutral light projected from a point of the world: behind the slab in focus, and under it on the floor. */
const Glow: React.FC<{ sc: Scene; cam: Cam; at: [number, number, number]; w: number; h: number; alpha: number }> = ({ sc, cam, at, w, h, alpha }) => {
  if (alpha < 0.004) return null;
  const q = project(cam, at);
  if (q.z > PERSP - 200) return null;
  const s = toScreen(sc, q);
  return (
    <div
      style={{
        position: "absolute", left: s.x - (w * s.k) / 2, top: s.y - (h * s.k) / 2, width: w * s.k, height: h * s.k, borderRadius: "50%",
        background: `radial-gradient(ellipse 50% 50% at 50% 50%, rgba(238,238,239,${alpha}) 0%, rgba(238,238,239,${alpha * 0.35}) 45%, rgba(238,238,239,0) 72%)`,
      }}
    />
  );
};

export const Fly: React.FC<{ spec: FlySpec }> = ({ spec }) => {
  const f = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const sc = React.useMemo(() => scene(spec, tall), [spec, tall]);
  const cues = React.useMemo(() => flyCues(spec), [spec]);
  const { W, H, wins, poses } = sc;
  const cam = camAt(sc, spec, f);

  // Screen speed of the aim, for the blur: flights get a little, a whip a lot.
  const a = camAt(sc, spec, f - 0.5), b = camAt(sc, spec, Math.min(sc.frames - 0.5, f + 0.5));
  const kS = PERSP / (PERSP + cam.pull);
  const vx = -(b.x - a.x) * kS;
  const vy = -(b.y - a.y) * kS;
  const whipping = f >= sc.whip || (spec.enter === "whip" && f < 12);

  const world = `translateZ(${(-cam.pull).toFixed(2)}px) rotateX(${cam.tilt.toFixed(3)}deg) rotateY(${cam.yaw.toFixed(3)}deg) translate3d(${(-cam.x).toFixed(2)}px,${(-cam.y).toFixed(2)}px,${(-cam.z).toFixed(2)}px)`;
  const wide = clamp01(cam.pull / PULL_PEAK);
  const focusOf = (i: number) => clamp01(Math.max(0, 1 - Math.abs(cam.winPos - i) * 1.25) + wide * 0.45);

  const stage = (
    <>
      <Stage cx={0.5} cy={0.4} level={spec.enter === "arrive" ? ramp(f, 0, 14) : 1} />
      <Glow sc={sc} cam={cam} at={[cam.x, 0, cam.z - 3400]} w={9000} h={900} alpha={0.1} />
      <Floor sc={sc} cam={cam} />
      {poses.map((p, i) => {
        const on = Math.max(0, 1 - Math.abs(cam.winPos - i));
        return (
          <React.Fragment key={i}>
            <Glow sc={sc} cam={cam} at={[p.x, p.y - 60, p.z - 300]} w={wins[i].w * 2.1} h={wins[i].h * 1.9} alpha={0.2 * on + 0.03} />
            <Glow sc={sc} cam={cam} at={[p.x, 0, p.z]} w={wins[i].w * 1.25} h={300} alpha={0.16 * on + 0.03} />
          </React.Fragment>
        );
      })}
      <Vignette strength={0.22} />
    </>
  );

  const title = spec.title ? localSpan(spec.beats, { text: "", beats: spec.title.beats }) : null;
  const leave = title ? ramp(f, title.to - 10, title.to, Easing.bezier(0.7, 0, 0.84, 0)) : 0;

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      {whipping ? <SpeedBlur vx={vx} vy={vy} amount={0.14} max={64}>{stage}</SpeedBlur> : stage}

      <SpeedBlur vx={vx} vy={vy} amount={0.14} max={whipping ? 64 : 10}>
        <div style={{ position: "absolute", inset: 0, perspective: PERSP, overflow: "hidden" }}>
          <div style={{ position: "absolute", left: W / 2, top: H / 2, width: 0, height: 0, transformStyle: "preserve-3d", transform: world }}>
            {poses.map((p, i) => (
              <div
                key={`r${i}`}
                style={{
                  position: "absolute", left: -wins[i].w / 2, top: 0, width: wins[i].w, height: 620, transformOrigin: "50% 0",
                  transform: `translate3d(${p.x}px,0px,${p.z}px) rotateY(${p.ry}deg) rotateX(90deg)`,
                  background: `linear-gradient(180deg, rgba(238,238,239,${(0.05 + 0.11 * focusOf(i)).toFixed(3)}) 0%, rgba(238,238,239,0.03) 45%, rgba(238,238,239,0) 90%)`,
                  filter: "blur(10px)",
                }}
              />
            ))}
            {poses.map((p, i) => {
              const st = spec.stations[i];
              const focus = focusOf(i);
              const blur = (1 - focus) * 3;
              const c = cap(st.slab.cap);
              return (
                <div
                  key={i}
                  style={{
                    position: "absolute", left: -wins[i].w / 2, top: -wins[i].h / 2, width: wins[i].w, height: wins[i].h,
                    transform: `translate3d(${p.x}px,${p.y}px,${p.z}px) rotateY(${p.ry}deg)`,
                    filter: blur > 0.3 ? `blur(${blur.toFixed(2)}px) brightness(${(0.62 + 0.38 * focus).toFixed(3)})` : undefined,
                  }}
                >
                  <div style={{ position: "absolute", inset: 0, zIndex: 1, borderRadius: st.slab.frame === "phone" ? wins[i].w * 0.158 : 10, boxShadow: "inset 0 1px 0 rgba(255,255,255,0.16)", pointerEvents: "none" }} />
                  <Slab def={st.slab} w={wins[i].w} at={st.slab.at?.(f, cues) ?? 0}>
                    {st.cover?.rows.map((r, j) => {
                      const shown = ramp(f, cues[`land${i}`] + r.after, cues[`land${i}`] + r.after + 3);
                      return shown < 1 ? <div key={j} style={{ position: "absolute", left: 0, right: 0, top: `${(r.y / c.h) * 100}%`, height: `${(r.h / c.h) * 100}%`, background: st.cover!.bg, opacity: 1 - shown }} /> : null;
                    })}
                  </Slab>
                </div>
              );
            })}
          </div>
        </div>
      </SpeedBlur>

      {spec.title && title && f <= title.to && (
        <div
          style={{
            position: "absolute", ...(tall ? { left: 0, right: 0, top: 190 } : { left: 112, top: 0, bottom: 60, display: "flex", flexDirection: "column", justifyContent: "center" }),
            transform: `translateX(${(-0.22 * f - 260 * leave).toFixed(2)}px)`, filter: leave > 0.02 ? `blur(${(leave * 12).toFixed(1)}px)` : undefined, textShadow: "0 2px 30px rgba(11,11,13,0.85)",
          }}
        >
          <SayLines say={spec.title.say} frame={f} from={title.from} to={title.to + 8} size={tall ? 92 : 112} subSize={tall ? 60 : 68} centre={tall} gap={tall ? 22 : 30} />
        </div>
      )}
      {spec.stations.map((s, i) => (s.caption ? <Caption key={i} text={s.caption.text} at={localSpan(spec.beats, s.caption)} bottom={tall ? 150 : 64} maxWidth={tall ? 900 : undefined} /> : null))}
    </AbsoluteFill>
  );
};

/** Title: the film's opening on its first screen, the title as large type while the camera arrives on the slab. */
export interface TitleSpec { kind: "title"; beats: [number, number]; slab: SlabDef; w: number; tallW: number; say: Say; exit?: "cut" | "whip" }
/** A Title is a Fly of one station; to fly on from the first screen without a cut, give a Fly `enter: "arrive"` and a `title` instead. */
export const titleAsFly = (t: TitleSpec): FlySpec => ({ kind: "fly", beats: t.beats, stations: [{ slab: t.slab, w: t.w, tallW: t.tallW }], land: [], enter: "arrive", exit: t.exit, title: { say: t.say, beats: [t.beats[0] + 0.5, Math.max(t.beats[0] + 2, t.beats[1] - 3)] } });
