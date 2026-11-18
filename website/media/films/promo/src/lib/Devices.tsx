// Real captures on plain slabs: a phone, a browser window, a terminal window. The frames are
// neutral and carry no maker's marks; everything inside them is a capture of the product.
import React from "react";
import { Freeze, Img, OffthreadVideo, staticFile } from "remotion";
import { C, MONO } from "./look";
import { FPS } from "../timeline";

/** The captures the film uses (site/public/media, staged under public/media), with their pixel sizes and lengths. */
export const CAPTURES = {
  // Native iPhone captures.
  "question-arrives": { file: "media/question-arrives.mp4", w: 1206, h: 2622, seconds: 11.9, marks: { asked: 2.3, tapped: 6.7, answered: 6.85 }, dissolves: [[69, 74], [201, 206], [249, 254]] },
  "voice-note": { file: "media/voice-note.mp4", w: 1206, h: 2622, seconds: 9, dissolves: [[105, 110]] },
  listen: { file: "media/listen.mp4", w: 1206, h: 2622, seconds: 8.5, dissolves: [[60, 65], [105, 110]] },
  "marks-video": { file: "media/marks-video.mp4", w: 1206, h: 2622, seconds: 11, dissolves: [[54, 59], [90, 95], [126, 131], [204, 209], [234, 239]] },
  // The web client: at phone width, and two focused desktop views.
  "page-pinned-web": { file: "media/page-pinned-web.mp4", w: 1170, h: 2532, seconds: 9.73 },
  "change-diff": { file: "media/change-diff.mp4", w: 1838, h: 1400, seconds: 14.53 },
  "schedule-history": { file: "media/schedule-history.mp4", w: 1838, h: 1280, seconds: 14.6 },
  // Terminal: an agent's own pane (omp), and the chooser.
  "agent-question": { file: "media/agent-question.mp4", w: 1824, h: 1992, seconds: 11.9, marks: { asked: 2.74, answered: 7.41 } },
  "chooser-question": { file: "media/chooser-question.mp4", w: 1756, h: 1344, seconds: 12.4, marks: { asked: 3.07, answered: 7.91 } },
} as const;
/** Stills (site/public/media, staged under public/media). */
export const STILLS = {
  chooser: { file: "media/still-chooser-full.png", w: 3020, h: 1752 },
  "agent-terminal": { file: "media/still-agent-terminal.png", w: 1864, h: 1464 },
  "alert-timer": { file: "media/alert-timer-dark.png", w: 1206, h: 2622 },
  "marks-video": { file: "media/marks-video-dark.png", w: 1206, h: 2622 },
  "question-buttons": { file: "media/question-buttons-dark.png", w: 1206, h: 2622 },
} as const;
export type StillName = keyof typeof STILLS;
export type CaptureName = keyof typeof CAPTURES;

/** A capture at a second of its own time, filling its box. */
export const Clip: React.FC<{ name: CaptureName; at: number; style?: React.CSSProperties }> = ({ name, at, style }) => {
  const c = CAPTURES[name];
  const last = Math.round(c.seconds * FPS) - 2;
  let f = Math.min(last, Math.max(0, Math.round(at * FPS)));
  // The iPhone takes cross-fade between their states; the film jumps each fade in one frame so no frame shows two states.
  for (const [a, b] of ("dissolves" in c ? c.dissolves : []) as readonly (readonly [number, number])[]) if (f > a && f < b) f = f - a < b - f ? a : b;
  return (
    <Freeze frame={f}>
      <OffthreadVideo src={staticFile(c.file)} muted style={{ width: "100%", height: "100%", display: "block", objectFit: "cover", ...style }} />
    </Freeze>
  );
};

/** A still under public/ (STILLS[name].file, or a texture path) filling its box. */
export const Still: React.FC<{ src: string; style?: React.CSSProperties }> = ({ src, style }) => <Img src={staticFile(src)} style={{ width: "100%", height: "100%", display: "block", objectFit: "cover", ...style }} />;

/** The outer height of a phone `w` wide holding a native iPhone capture (1206 x 2622). */
export const phoneH = (w: number) => Math.round((w - 2 * Math.round(w * 0.02)) * (2622 / 1206) + 2 * Math.round(w * 0.02));

/** A phone slab `w` wide around a native iPhone capture; the capture brings its own rounded corners and status bar. */
export const Phone: React.FC<{ w: number; children: React.ReactNode; shadow?: boolean; style?: React.CSSProperties }> = ({ w, children, shadow = true, style }) => {
  const pad = Math.round(w * 0.02);
  const radius = Math.round(w * 0.158);
  return (
    <div
      style={{
        width: w, height: phoneH(w), boxSizing: "border-box", padding: pad, borderRadius: radius, background: "#000",
        boxShadow: `inset 0 0 0 ${Math.max(1.5, w * 0.004)}px ${C.rule2}${shadow ? `, 0 ${w * 0.08}px ${w * 0.2}px -${w * 0.06}px rgba(0,0,0,0.75)` : ""}`,
        ...style,
      }}
    >
      <div style={{ width: "100%", height: "100%", borderRadius: radius - pad, overflow: "hidden", background: C.paper }}>{children}</div>
    </div>
  );
};

/** The outer height of a window `w` wide around a capture of the given pixel size. */
export const windowH = (w: number, capW: number, capH: number) => Math.round((w * capH) / capW + Math.round(Math.min(46, Math.max(26, w * 0.034))));

/** A browser or terminal window `w` wide around a capture. */
export const Window: React.FC<{ w: number; capW: number; capH: number; kind: "browser" | "terminal"; label?: string; children: React.ReactNode; shadow?: boolean; style?: React.CSSProperties }> = ({ w, capW, capH, kind, label, children, shadow = true, style }) => {
  const bar = Math.round(Math.min(46, Math.max(26, w * 0.034)));
  const dot = Math.round(bar * 0.26);
  return (
    <div style={{ width: w, height: windowH(w, capW, capH), borderRadius: 10, overflow: "hidden", background: kind === "terminal" ? C.terminal : C.paper2, boxShadow: `0 0 0 1px ${C.rule2}${shadow ? `, 0 ${w * 0.04}px ${w * 0.1}px -${w * 0.03}px rgba(0,0,0,0.7)` : ""}`, ...style }}>
      <div style={{ height: bar, display: "flex", alignItems: "center", gap: bar * 0.5, borderBottom: `1px solid ${C.rule}`, boxSizing: "border-box" }}>
        <div style={{ display: "flex", gap: dot * 0.7, marginLeft: dot * 1.4 }}>
          {[0, 1, 2].map((i) => (
            <div key={i} style={{ width: dot, height: dot, borderRadius: dot, background: C.rule2 }} />
          ))}
        </div>
        {kind === "browser" ? <div style={{ flex: 1, maxWidth: "46%", height: bar * 0.52, margin: "0 auto", translate: `-${bar}px 0`, borderRadius: 6, background: C.paper3 }} /> : <div style={{ fontFamily: MONO, fontSize: bar * 0.4, color: C.muted }}>{label ?? ""}</div>}
      </div>
      <div style={{ width: w, height: (w * capH) / capW, overflow: "hidden" }}>{children}</div>
    </div>
  );
};
