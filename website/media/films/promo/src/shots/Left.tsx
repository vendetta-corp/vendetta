// left: three terminal windows in one dark space (the chooser, a Claude Code pane, an omp pane)
// and a camera that visits them. Frame 0 is open's last frame: the chooser capture flat over the
// whole frame; the camera pulls back until it is a window in the space, flies to the Claude Code
// pane, then to the omp pane, which is working when the camera lands and asks its question near
// beat 16. The last six frames start a whip-pan to the right.
// Motion skeleton from the terminal-3d card: a table of window poses and the camera as their
// inverse transform, a side view of 8-10 degrees at every stop, 22-frame flights on an asymmetric
// in-out with a sine pull-out on the way, depth of field by distance from the stop, directional
// blur by screen speed, a floor grid drawn with the same projection as the world.
// Local helper: SpeedBlur (the card's fixture), since lib/ has none.
import React from "react";
import { AbsoluteFill, Easing, useCurrentFrame, useVideoConfig } from "remotion";
import { C, Stage, Vignette, clamp01, mix, ramp } from "../lib/look";
import { Caption } from "../lib/Caption";
import { CAPTURES, Clip, STILLS, Still, Window, windowH } from "../lib/Devices";
import { FPS, H as WIDE_H, TEXT, W as WIDE_W, dur, localBeat, textSpan } from "../timeline";
import { TALL_JOIN } from "./Open";

const PERSP = 1800;
const TILT = -4;
const PULL_PEAK = 1250;
const swift = Easing.bezier(0.4, 0, 0.2, 1);

const CH = STILLS.chooser;
const CL = STILLS["agent-terminal"];
const OMP = CAPTURES["agent-question"];
type Pose = { x: number; y: number; z: number; ry: number };

// ── Beats (frames inside the shot).
const LAST = dur("left") - 1;
const PULLBACK = [0, 20] as const;
const FLIGHT = 22; // frames a flight takes
const FLY = [
  [localBeat("left", 11), localBeat("left", 11) + FLIGHT],
  [localBeat("left", 15), localBeat("left", 15) + FLIGHT],
] as const;
const ASKS = FLY[1][1] + 12; // the omp pane's question appears here
const WHIP0 = dur("left") - 6;


// The Claude Code pane prints its last blocks while the camera rests on it: rows of the capture
// (y in its own pixels) stay covered with the pane's background until their frame.
const CL_BG = "#101114";
const CL_ROWS = [
  { y: 984, h: 72, at: FLY[0][1] }, // "One clean run doesn't prove much..."
  { y: 1090, h: 36, at: FLY[0][1] + 8 }, // Bash(for i in $(seq 50)...)
  { y: 1126, h: 38, at: FLY[0][1] + 16 }, // Running... (38/50)
];
export const LEFT_CUES: Record<string, number> = { pullBack: 0, flight1: FLY[0][0], land1: FLY[0][1], print1: CL_ROWS[0].at, print2: CL_ROWS[1].at, print3: CL_ROWS[2].at, flight2: FLY[1][0], land2: FLY[1][1], question: ASKS, whip: WHIP0 };
const restEase = Easing.bezier(0.35, 0.1, 0.65, 0.9);

// ── The scene, once per frame shape: the wide film's, and the tall cut's (1080 x 1920), where each
// window is as wide as the frame lets its key part be read and the camera aims at that part: the
// chooser's agent lists, the Claude pane's text column, the omp pane's question.
const scene = (tall: boolean) => {
  const W = tall ? WIDE_H : WIDE_W;
  const H = tall ? WIDE_W : WIDE_H;
  const FLOOR_Y = tall ? 1100 : 640;
  // Windows: laid out at the size they are shown at when the camera rests on them (the chooser
  // at the size it covers the frame at, since frame 0 shows it 1:1), so nothing is scaled up.
  const CL_CROP = tall ? CL.h : 994; // the pane's lower rows, of 1464
  const OMP_TOP = tall ? 40 : 280; // rows of the omp capture left above the window
  const OMP_CROP = tall ? 1780 : 1490; // and how many are shown, of 1992
  const WINS = [
    { w: tall ? TALL_JOIN.w : 1920, capW: CH.w, capH: CH.h, label: "vendetta" },
    { w: tall ? 1560 : 1500, capW: CL.w, capH: CL_CROP, label: "claude" },
    { w: tall ? 1200 : 1000, capW: OMP.w, capH: OMP_CROP, label: "omp" },
  ].map((v) => ({ ...v, h: windowH(v.w, v.capW, v.capH) }));
  const stand = (i: number) => FLOOR_Y - WINS[i].h / 2 - 70; // tall: every window 70 px above the floor
  const POSES: Pose[] = tall
    ? [
        { x: -2500, y: stand(0), z: -220, ry: 22 },
        { x: 0, y: stand(1), z: 260, ry: -14 },
        { x: 1500, y: stand(2), z: -160, ry: 26 },
      ]
    : [
        { x: -1700, y: 0, z: -220, ry: 22 },
        { x: 0, y: 150, z: 260, ry: -14 },
        { x: 1180, y: 130, z: -160, ry: 26 },
      ];
  // Camera stops. `lift` moves the aim below the window's centre so the window sits above the caption;
  // `ax` moves it along the window, from its centre (tall: to the part of the pane the frame shows).
  // Stop 0 is the join: the chooser's capture (not its title bar) centred, square on, at 1:1.
  const CHOOSER_REST = 1400; // px the chooser is wide at rest
  const BAR0 = WINS[0].h - (WINS[0].w * CH.h) / CH.w; // its title bar
  // A rest pushes in by `push` (px of camera distance) and travels `pan` along the window; the chooser's
  // rest is a push of 11% toward the row that matters, "1: Add rate limiting" with its question mark.
  const STOPS = tall
    ? [
        // The join: TALL_JOIN, as open leaves it.
        { win: 0, view: 0, tilt: 0, ax: W / 2 - TALL_JOIN.left - WINS[0].w / 2, pan: 0, lift: H / 2 - TALL_JOIN.top - WINS[0].h / 2 + BAR0, pull: 0, push: 0, rest: [0, 0] },
        { win: 0, view: 9, tilt: TILT, ax: -860, pan: -150, lift: 208, pull: PERSP * (1 / 0.755 - 1), push: 275, rest: [PULLBACK[1], FLY[0][0]] },
        { win: 1, view: -8, tilt: TILT, ax: -224, pan: 0, lift: 160, pull: 0, push: 180, rest: [FLY[0][1], FLY[1][0]] },
        { win: 2, view: 10, tilt: TILT, ax: -45, pan: -40, lift: 160, pull: 0, push: 360, rest: [FLY[1][1], WHIP0] },
      ]
    : [
        { win: 0, view: 0, tilt: 0, ax: 0, pan: 0, lift: BAR0 / 2 + (((WINS[0].w * CH.h) / CH.w - H) / 2 - Math.round(((WINS[0].w * CH.h) / CH.w - H) / 2)), pull: 0, push: 0, rest: [0, 0] },
        { win: 0, view: 9, tilt: TILT, ax: 0, pan: -180, lift: 122, pull: PERSP * (WINS[0].w / CHOOSER_REST - 1), push: 272, rest: [PULLBACK[1], FLY[0][0]] },
        { win: 1, view: -8, tilt: TILT, ax: 0, pan: 0, lift: 80, pull: 0, push: 180, rest: [FLY[0][1], FLY[1][0]] },
        { win: 2, view: 10, tilt: TILT, ax: 0, pan: -70, lift: 80, pull: 0, push: 360, rest: [FLY[1][1], WHIP0] },
      ];
  return { tall, W, H, FLOOR_Y, CL_CROP, OMP_TOP, WINS, POSES, STOPS };
};
type Scene = ReturnType<typeof scene>;
const SCENES = { wide: scene(false), tall: scene(true) };

const camAt = ({ STOPS, POSES }: Scene, f: number) => {
  let s = ramp(f, PULLBACK[0], PULLBACK[1], swift);
  let pull = 0;
  FLY.forEach(([a, b], i) => {
    s += ramp(f, a, b, swift);
    const raw = clamp01((f - a) / (b - a));
    pull += Math.sin(Math.PI * Math.pow(raw, 0.85)) * PULL_PEAK * (i === 0 ? 0.9 : 1.05);
  });
  const i0 = Math.min(STOPS.length - 2, Math.floor(s));
  const k = s - i0;
  const at = (i: number) => {
    const st = STOPS[i];
    const p = POSES[st.win];
    // A rest is a slow push and a slight orbit, never a dead frame.
    // It starts in the landing's tail and runs into the take-off, so its ends are never seen as stops.
    const r = st.rest[1] > st.rest[0] ? restEase(clamp01((f - st.rest[0] + 12) / (st.rest[1] - st.rest[0] + 24))) : 0;
    const turn = (p.ry * Math.PI) / 180;
    const ax = st.ax + st.pan * r;
    return { x: p.x + ax * Math.cos(turn), y: p.y + st.lift, z: p.z - ax * Math.sin(turn), ry: p.ry, view: st.view + (st.view > 0 ? -5 : 5) * (r - 0.5) * (i === 0 ? 0 : 1), tilt: st.tilt, pull: st.pull + st.push * (1 - r), win: st.win };
  };
  const a = at(i0), b = at(i0 + 1);
  // The whip: the aim leaves to the right on an ease-in and is still accelerating on the last frame.
  const whip = 1000 * Math.pow(clamp01((f - WHIP0) / 6), 2.5);
  const view = mix(a.view, b.view, k);
  const ry = mix(a.ry, b.ry, k);
  return {
    x: mix(a.x, b.x, k) + whip, y: mix(a.y, b.y, k), z: mix(a.z, b.z, k),
    tilt: mix(a.tilt, b.tilt, k), yaw: view - ry, pull: pull + mix(a.pull, b.pull, k), winPos: mix(a.win, b.win, k),
  };
};
type Cam = ReturnType<typeof camAt>;

// The same chain as the world's CSS transform: translateZ(-pull) rotateX(tilt) rotateY(yaw) translate(-aim).
const project = (cam: Cam, p: [number, number, number]) => {
  const x0 = p[0] - cam.x, y0 = p[1] - cam.y, z0 = p[2] - cam.z;
  const ty = (cam.yaw * Math.PI) / 180, tx = (cam.tilt * Math.PI) / 180;
  const x1 = x0 * Math.cos(ty) + z0 * Math.sin(ty);
  const z1 = -x0 * Math.sin(ty) + z0 * Math.cos(ty);
  const y2 = y0 * Math.cos(tx) - z1 * Math.sin(tx);
  const z2 = y0 * Math.sin(tx) + z1 * Math.cos(tx) - cam.pull;
  return { x: x1, y: y2, z: z2 };
};
const toScreen = ({ W, H }: Scene, q: { x: number; y: number; z: number }) => {
  const k = PERSP / (PERSP - q.z);
  return { x: W / 2 + q.x * k, y: H / 2 + q.y * k, k };
};

// ── The floor: a grid projected line by line (constant stroke, no shimmer), fading with distance.
const Floor: React.FC<{ sc: Scene; cam: Cam }> = ({ sc, cam }) => {
  const { W, H, FLOOR_Y } = sc;
  const west = sc.tall ? -26 : -18; // the tall chooser stands further left
  const segs: React.ReactNode[] = [];
  const CELL = 240;
  const near = PERSP - 120;
  const line = (a: [number, number, number], b: [number, number, number], key: string) => {
    const N = 10;
    for (let j = 0; j < N; j++) {
      const pa = project(cam, [mix(a[0], b[0], j / N), a[1], mix(a[2], b[2], j / N)]);
      const pb = project(cam, [mix(a[0], b[0], (j + 1) / N), a[1], mix(a[2], b[2], (j + 1) / N)]);
      if (pa.z > near || pb.z > near) continue;
      const depth = PERSP - (pa.z + pb.z) / 2;
      const op = clamp01(1.3 - depth / 5200);
      if (op < 0.02) continue;
      const sa = toScreen(sc, pa), sb = toScreen(sc, pb);
      segs.push(<line key={`${key}${j}`} x1={sa.x} y1={sa.y} x2={sb.x} y2={sb.y} strokeOpacity={op * op} />);
    }
  };
  for (let i = west; i <= 18; i++) line([i * CELL, FLOOR_Y, -3600], [i * CELL, FLOOR_Y, 2400], `c${i}`);
  for (let j = -15; j <= 10; j++) line([west * CELL, FLOOR_Y, j * CELL], [4320, FLOOR_Y, j * CELL], `r${j}`);
  return (
    <svg width={W} height={H} style={{ position: "absolute", inset: 0 }}>
      <g stroke="rgba(238,238,239,0.36)" strokeWidth={1.3}>{segs}</g>
    </svg>
  );
};

/** A soft neutral light projected from a point of the world: behind the window in focus, and under it on the floor. */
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

/** Directional blur by screen speed (px per frame); off when nothing moves fast. */
const SpeedBlur: React.FC<{ id: string; vx: number; vy: number; amount: number; max: number; children: React.ReactNode }> = ({ id, vx, vy, amount, max, children }) => {
  const sd = Math.min(max, Math.hypot(vx, vy) * amount);
  const fill: React.CSSProperties = { position: "absolute", inset: 0 };
  if (sd < 0.35) return <div style={fill}>{children}</div>;
  const deg = (Math.atan2(vy, vx) * 180) / Math.PI;
  return (
    <div style={fill}>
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

export const Left: React.FC = () => {
  const f = useCurrentFrame();
  const { width, height } = useVideoConfig();
  const sc = height > width ? SCENES.tall : SCENES.wide;
  const { tall, W, H, FLOOR_Y, CL_CROP, OMP_TOP, WINS, POSES } = sc;
  const cam = camAt(sc, f);

  // Screen speed of the aim, for the blur: flights get a little, the whip a lot.
  const a = camAt(sc, f - 0.5), b = camAt(sc, Math.min(LAST + 0.5, f + 0.5));
  const kS = PERSP / (PERSP + cam.pull);
  const vx = -(b.x - a.x) * kS;
  const vy = -(b.y - a.y) * kS;
  const whipping = f >= WHIP0;

  const world = `translateZ(${(-cam.pull).toFixed(2)}px) rotateX(${cam.tilt.toFixed(3)}deg) rotateY(${cam.yaw.toFixed(3)}deg) translate3d(${(-cam.x).toFixed(2)}px,${(-cam.y).toFixed(2)}px,${(-cam.z).toFixed(2)}px)`;
  const wide = clamp01(cam.pull / PULL_PEAK);
  const focusOf = (i: number) => clamp01(Math.max(0, 1 - Math.abs(cam.winPos - i) * 1.25) + wide * 0.45);
  // The omp capture at its own speed, timed so its question appears on ASKS.
  const ompAt = OMP.marks.asked + (f - ASKS) / FPS;

  const panes = [
    <Still key="c" src={CH.file} />,
    <div key="a" style={{ position: "relative", width: "100%", height: "100%" }}>
      <Still src={CL.file} style={{ objectPosition: "50% 100%" }} />
      {CL_ROWS.map((r, i) => {
        const k = WINS[1].w / CL.w;
        const shown = ramp(f, r.at, r.at + 3);
        return shown < 1 ? <div key={i} style={{ position: "absolute", left: 0, right: 0, top: (r.y - (CL.h - CL_CROP)) * k, height: r.h * k, background: CL_BG, opacity: 1 - shown }} /> : null;
      })}
    </div>,
    <div key="o" style={{ width: WINS[2].w, height: (WINS[2].w * OMP.h) / OMP.w, marginTop: (-OMP_TOP * WINS[2].w) / OMP.w }}>
      <Clip name="agent-question" at={ompAt} />
    </div>,
  ];

  const stage = (
    <>
      <Stage cx={0.5} cy={0.4} level={ramp(f, 0, 10)} />
      <Glow sc={sc} cam={cam} at={[cam.x, FLOOR_Y, cam.z - 3400]} w={9000} h={900} alpha={0.1} />
      <Floor sc={sc} cam={cam} />
      {POSES.map((p, i) => {
        const on = Math.max(0, 1 - Math.abs(cam.winPos - i));
        return (
          <React.Fragment key={i}>
            <Glow sc={sc} cam={cam} at={[p.x, p.y - 60, p.z - 300]} w={WINS[i].w * 2.1} h={WINS[i].h * 1.9} alpha={0.2 * on + 0.03} />
            <Glow sc={sc} cam={cam} at={[p.x, FLOOR_Y, p.z]} w={WINS[i].w * 1.25} h={300} alpha={0.16 * on + 0.03} />
          </React.Fragment>
        );
      })}
      <Vignette strength={0.22} />
    </>
  );

  return (
    <AbsoluteFill style={{ background: C.stage, overflow: "hidden" }}>
      {whipping ? <SpeedBlur id="left-whip-stage" vx={vx} vy={vy} amount={0.14} max={64}>{stage}</SpeedBlur> : stage}

      <SpeedBlur id="left-speed" vx={vx} vy={vy} amount={0.14} max={whipping ? 64 : 10}>
        <div style={{ position: "absolute", inset: 0, perspective: PERSP, overflow: "hidden" }}>
          <div style={{ position: "absolute", left: W / 2, top: H / 2, width: 0, height: 0, transformStyle: "preserve-3d", transform: world }}>
            {POSES.map((p, i) => (
              <div
                key={`r${i}`}
                style={{
                  position: "absolute", left: -WINS[i].w / 2, top: 0, width: WINS[i].w, height: 620, transformOrigin: "50% 0",
                  transform: `translate3d(${p.x}px,${FLOOR_Y}px,${p.z}px) rotateY(${p.ry}deg) rotateX(90deg)`,
                  background: `linear-gradient(180deg, rgba(238,238,239,${(0.05 + 0.11 * focusOf(i)).toFixed(3)}) 0%, rgba(238,238,239,0.03) 45%, rgba(238,238,239,0) 90%)`,
                  filter: "blur(10px)",
                }}
              />
            ))}
            {POSES.map((p, i) => {
              const focus = focusOf(i);
              const blur = (1 - focus) * 3;
              return (
                <div
                  key={i}
                  style={{
                    position: "absolute", left: -WINS[i].w / 2, top: -WINS[i].h / 2, width: WINS[i].w, height: WINS[i].h,
                    transform: `translate3d(${p.x}px,${p.y}px,${p.z}px) rotateY(${p.ry}deg)`,
                    filter: blur > 0.3 ? `blur(${blur.toFixed(2)}px) brightness(${(0.62 + 0.38 * focus).toFixed(3)})` : undefined,
                  }}
                >
                  <div style={{ position: "absolute", inset: 0, zIndex: 1, borderRadius: 10, boxShadow: "inset 0 1px 0 rgba(255,255,255,0.16)", pointerEvents: "none" }} />
                  <Window w={WINS[i].w} capW={WINS[i].capW} capH={WINS[i].capH} kind="terminal" label={WINS[i].label}>
                    {panes[i]}
                  </Window>
                </div>
              );
            })}
          </div>
        </div>
      </SpeedBlur>

      <Caption text={TEXT.left.text} at={textSpan("left", "left")} bottom={tall ? 150 : 64} maxWidth={tall ? 900 : undefined} />
      <Caption text={TEXT.terminal.text} at={textSpan("left", "terminal")} bottom={tall ? 150 : 64} maxWidth={tall ? 900 : undefined} />
    </AbsoluteFill>
  );
};
