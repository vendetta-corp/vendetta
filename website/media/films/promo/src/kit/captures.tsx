// The captures the films use and the slabs they stand on. Every interface on screen is one of
// these: a real capture from site/public/media (staged under public/media by render.ts).
import React from "react";
import { Freeze, Img, OffthreadVideo, staticFile } from "remotion";
import { C } from "../lib/look";
import { Phone, Window, phoneH, windowH } from "../lib/Devices";
import { FPS } from "./grid";

export interface Capture {
  /** Under public/. */
  file: string;
  w: number;
  h: number;
  /** A clip's length; a still has none. */
  seconds?: number;
  /** Named moments of a clip, in its seconds (media/manifest/<slug>.json `marks`, or read off its frames). */
  marks?: Record<string, number>;
  /** Native iPhone captures cross-fade between their states: [first, last] frame of each fade (analysis/dissolves.py). */
  dissolves?: [number, number][];
}

/** Add a capture here before using it; a film stages only the ones its shots name. */
export const CAPS = {
  // Terminal.
  "chooser-question": { file: "media/chooser-question.mp4", w: 1756, h: 1344, seconds: 12.4, marks: { asked: 3.07, answered: 7.91 } },
  "chooser-jump": { file: "media/chooser-jump.mp4", w: 1920, h: 1308, seconds: 10.03 },
  "agent-question": { file: "media/agent-question.mp4", w: 1824, h: 1992, seconds: 11.9, marks: { asked: 2.74, answered: 7.41 } },
  restore: { file: "media/restore.mp4", w: 1920, h: 1308, seconds: 8.2 },
  // Native iPhone (sequences of states).
  "question-arrives": { file: "media/question-arrives.mp4", w: 1206, h: 2622, seconds: 11.9, marks: { asked: 2.3, tapped: 6.7, answered: 6.85 }, dissolves: [[69, 74], [201, 206], [249, 254]] },
  approval: { file: "media/approval.mp4", w: 1206, h: 2622, seconds: 9.3, marks: { allowed: 3.5, reported: 5.3 }, dissolves: [[105, 110], [159, 164]] },
  "new-agent": { file: "media/new-agent.mp4", w: 1206, h: 2622, seconds: 8, marks: { menu: 4 }, dissolves: [[120, 125]] },
  // The web client.
  "change-diff": { file: "media/change-diff.mp4", w: 1838, h: 1400, seconds: 14.53, marks: { lineMarked: 3.9, typed: 7.8, added: 8.1 } },
  "marks-photo": { file: "media/marks-photo.mp4", w: 1840, h: 1240, seconds: 14.23 },
  "schedule-history": { file: "media/schedule-history.mp4", w: 1838, h: 1280, seconds: 14.6 },
  // film-friends: Dessi's trail-maps project, shared with Tom and Rui.
  "share-project-web": { file: "media/share-project-web.mp4", w: 1170, h: 2532, seconds: 12.27, marks: { sheet: 3.0, chosen: 6.2, shared: 8.4 } },
  "share-project": { file: "media/share-project.mp4", w: 1206, h: 2622, seconds: 10, marks: { menu: 2.1, sheet: 3.5, picker: 5.3, chosen: 6.5 }, dissolves: [[60, 65], [102, 107], [157, 160], [192, 197]] },
  "container-project-web": { file: "media/container-project-web-dark.png", w: 1170, h: 2532 },
  "settings-people": { file: "media/still-settings-people-focus-dark.png", w: 1838, h: 1280 },
  "beat-friends": { file: "media/beat-friends-dark.png", w: 1206, h: 2622 },
  "end-share": { file: "media/end-share-dark.png", w: 1206, h: 2622 },
  // film-founders: Ilya's company, project northwind.
  "company-overview": { file: "media/company-overview.png", w: 1838, h: 1280 },
  "team-tree": { file: "media/team-tree.mp4", w: 2038, h: 1360, seconds: 11.3, marks: { tree: 3.33, question: 7.77 } },
  "webhook-run": { file: "media/webhook-run.mp4", w: 1838, h: 1280, seconds: 12.5, marks: { history: 2.17, overview: 8.47, newAgent: 9.33 } },
  "listen-web": { file: "media/listen-web.mp4", w: 1170, h: 2532, seconds: 11.95, marks: { menu: 3.47, listen: 4.83, player: 5.07, stopped: 7.53 } },
  "company-pricing-web": { file: "media/company-pricing-web.png", w: 1170, h: 2532 },
  "beat-company": { file: "media/beat-company-dark.png", w: 1206, h: 2622 },
  // film-video: Lena's launch-film project, the chat "40-second cut".
  "marks-video-web": { file: "media/marks-video-web.mp4", w: 1170, h: 2532, seconds: 14.83, marks: { viewer: 2.03, marks: 3.6, boxed: 5.67, noted: 7.4, seek: 8.8, in: 10.8, segment: 12.17, noted2: 13.3 } },
  "voice-note-web": { file: "media/voice-note-web.mp4", w: 1170, h: 2532, seconds: 10.93, marks: { held: 3.0, sent: 6.3, answered: 7.37 } },
  "working-line-web": { file: "media/working-line-web.mp4", w: 1170, h: 2532, seconds: 11.03, marks: { opened: 3.63 } },
  "cue-sheet-web": { file: "media/cue-sheet-web.mp4", w: 1170, h: 2532, seconds: 14, marks: { menu: 5.77, dialog: 7.13, typed: 10.5, saved: 10.97 } },
  "marks-audio": { file: "media/marks-audio.mp4", w: 1840, h: 1240, seconds: 14.93, marks: { waveform: 2.23, segment: 7.73, note: 8.87, sent: 10.83 } },
  // film-families: Peter and Ani, project groceries.
  "page-pinned-web": { file: "media/page-pinned-web.mp4", w: 1170, h: 2532, seconds: 9.7, marks: { oliveOil: 3.27, lemons: 4.73, eggs: 6.17 } },
  "simple-advanced-web": { file: "media/simple-advanced-web.mp4", w: 1170, h: 2532, seconds: 13.2, marks: { settings: 3.63, switched: 6.4, list: 9.27 } },
  "family-chat-web": { file: "media/family-chat-web.png", w: 1170, h: 2532 },
  "add-person": { file: "media/add-person-dark.png", w: 1206, h: 2622 },
  "family-list": { file: "media/family-list-dark.png", w: 1206, h: 2622 },
} satisfies Record<string, Capture>;
export type CapName = keyof typeof CAPS;
export const cap = (name: CapName): Capture => CAPS[name];

/** A capture at a second of its own time, filling its box. A still ignores the time. */
export const Cap: React.FC<{ name: CapName; at?: number; style?: React.CSSProperties }> = ({ name, at = 0, style }) => {
  const c = cap(name);
  const fit: React.CSSProperties = { width: "100%", height: "100%", display: "block", objectFit: "cover", ...style };
  if (c.seconds === undefined) return <Img src={staticFile(c.file)} style={fit} />;
  const last = Math.round(c.seconds * FPS) - 2;
  let f = Math.min(last, Math.max(0, Math.round(at * FPS)));
  // Each cross-fade is jumped in one frame, so no frame shows two states.
  for (const [a, b] of c.dissolves ?? []) if (f > a && f < b) f = f - a < b - f ? a : b;
  return (
    <Freeze frame={f}>
      <OffthreadVideo src={staticFile(c.file)} muted style={fit} />
    </Freeze>
  );
};

/** A capture's second for a frame of its shot; `cue` holds the shot's own cue frames (see each shot's cues). */
export type TimeFn = (frame: number, cue: Record<string, number>) => number;
/** The capture stays on one second (a state). */
export const hold = (second: number): TimeFn => () => second;
/** The capture plays from `second` at the shot's frame `from`. */
export const play = (second: number, from = 0, rate = 1): TimeFn => (f) => second + ((f - from) / FPS) * rate;
/**
 * The capture's `second` (a mark: the question appears, the answer lands) falls on the shot's cue
 * `name` plus `after` frames, and plays at `rate` around it, never before `min` or after `max`.
 */
export const pin = (second: number, name: string, o: { after?: number; rate?: number; min?: number; max?: number } = {}): TimeFn => (f, cue) => {
  if (cue[name] === undefined) throw new Error(`no cue ${name}`);
  return Math.min(o.max ?? Infinity, Math.max(o.min ?? 0, second + ((f - cue[name] - (o.after ?? 0)) / FPS) * (o.rate ?? 1)));
};

/** What stands in a shot: a capture on a phone, a browser window, a terminal window, or a page (the web client at phone width). */
export interface SlabDef {
  cap: CapName;
  frame: "phone" | "browser" | "terminal" | "page";
  /** A terminal window's title. */
  label?: string;
  /** Rows of the capture a window shows, in capture pixels (the rest is cut off above and below). */
  crop?: { top: number; h: number };
  /** The rows shown in the tall frame, when they differ. */
  tallCrop?: { top: number; h: number };
  /** The capture's time through the shot; default: its first frame. */
  at?: TimeFn;
}
/** The slab as the frame shape shows it. */
export const forFrame = (d: SlabDef, tall: boolean): SlabDef => (tall && d.tallCrop ? { ...d, crop: d.tallCrop } : d);
const pagePad = (w: number) => Math.round(w * 0.03);
const rows = (d: SlabDef) => d.crop?.h ?? cap(d.cap).h;
/** The outer height of a slab `w` wide. */
export const slabH = (d: SlabDef, w: number) => {
  const c = cap(d.cap);
  if (d.frame === "phone") return phoneH(w);
  if (d.frame === "page") return Math.round((w - 2 * pagePad(w)) * (c.h / c.w) + 2 * pagePad(w));
  return windowH(w, c.w, rows(d));
};
/** Where the capture sits inside a slab `w` wide: its left, top, and width in slab pixels. */
export const slabScreen = (d: SlabDef, w: number) => {
  const c = cap(d.cap);
  const pad = d.frame === "phone" ? Math.round(w * 0.02) : d.frame === "page" ? pagePad(w) : 0;
  const sw = w - 2 * pad;
  const top = d.frame === "phone" || d.frame === "page" ? pad : slabH(d, w) - (w * rows(d)) / c.w;
  return { left: pad, top, w: sw, k: sw / c.w, h: (sw * rows(d)) / c.w, cropTop: d.crop?.top ?? 0 };
};

/** A slab `w` wide with its capture at second `at`. `over` is drawn over the capture, in capture-fraction space. */
export const Slab: React.FC<{ def: SlabDef; w: number; at?: number; shadow?: boolean; style?: React.CSSProperties; children?: React.ReactNode }> = ({ def, w, at = 0, shadow = true, style, children }) => {
  const c = cap(def.cap);
  const body = (
    <div style={{ position: "relative", width: "100%", height: "100%" }}>
      <Cap name={def.cap} at={at} />
      {children}
    </div>
  );
  if (def.frame === "phone") return <Phone w={w} shadow={shadow} style={style}>{body}</Phone>;
  if (def.frame === "page") {
    const pad = pagePad(w);
    return (
      <div style={{ width: w, height: slabH(def, w), boxSizing: "border-box", padding: pad, borderRadius: Math.round(w * 0.075), background: C.paper3, boxShadow: shadow ? `0 ${w * 0.08}px ${w * 0.2}px -${w * 0.06}px rgba(0,0,0,0.75)` : undefined, ...style }}>
        <div style={{ width: "100%", height: "100%", borderRadius: Math.round(w * 0.04), overflow: "hidden", background: C.paper }}>{body}</div>
      </div>
    );
  }
  const full = (w * c.h) / c.w;
  return (
    <Window w={w} capW={c.w} capH={rows(def)} kind={def.frame} label={def.label} shadow={shadow} style={style}>
      <div style={{ position: "relative", width: w, height: full, marginTop: (-(def.crop?.top ?? 0) * w) / c.w }}>
        <Cap name={def.cap} at={at} />
        {children}
      </div>
    </Window>
  );
};
