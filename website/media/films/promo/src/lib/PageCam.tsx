// A 2.5D camera over a captured window: the texture is a plane, (cx, cy) is the point of the
// page (in its CSS pixels, the coordinates of layout.json) held at the centre of the frame,
// zoom is output pixels per CSS pixel. Children are positioned in page pixels and move with it.
// Magnification is the CSS `zoom` property, never transform scale, so Chromium rasterises the
// tilted layer at its enlarged size and text stays sharp.
import React from "react";
import { AbsoluteFill, Img, interpolate, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import { EASE, mix } from "./look";
import { H as WIDE_H, W as WIDE_W } from "../timeline";

export interface CamKey {
  frame: number;
  cx: number;
  cy: number;
  zoom: number;
  /** Degrees; positive leans the top away. */
  rotX?: number;
  /** Degrees; positive sends the right edge back (seen from the left). */
  rotY?: number;
  rotZ?: number;
  /** Perspective in pixels at zoom 1 (default 1400; smaller is stronger). */
  persp?: number;
  /** The curve of the move that arrives at this key. */
  ease?: (t: number) => number;
}
export interface CamState { cx: number; cy: number; zoom: number; rotX: number; rotY: number; rotZ: number; persp: number }

/** The camera at a frame. */
export function camAt(keys: CamKey[], frame: number, ease: (t: number) => number = EASE.inOut): CamState {
  let a = keys[0];
  let b = keys[keys.length - 1];
  if (frame <= keys[0].frame) b = a;
  else if (frame >= b.frame) a = b;
  else
    for (let i = 0; i < keys.length - 1; i++)
      if (frame >= keys[i].frame && frame <= keys[i + 1].frame) {
        a = keys[i];
        b = keys[i + 1];
        break;
      }
  const t = a.frame === b.frame ? 1 : interpolate(frame, [a.frame, b.frame], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: b.ease ?? ease });
  const v = (k: keyof CamKey, d = 0) => mix((a[k] as number | undefined) ?? d, (b[k] as number | undefined) ?? d, t);
  return { cx: v("cx"), cy: v("cy"), zoom: v("zoom"), rotX: v("rotX"), rotY: v("rotY"), rotZ: v("rotZ"), persp: v("persp", 1400) };
}

/** The zoom at which a page `pageW` wide fills the frame, and its centre. */
export const fill = (pageW: number, pageH: number, w = WIDE_W, h = WIDE_H) => ({ cx: pageW / 2, cy: pageH / 2, zoom: Math.max(w / pageW, h / pageH) });

export const PageCam: React.FC<{
  /** The page texture under public/, or nothing for a plane made only of children. */
  src?: string;
  pageW: number;
  pageH: number;
  keys?: CamKey[];
  /** A camera computed by the shot, instead of keys. */
  cam?: CamState;
  bg?: string;
  /** A CSS filter on the page texture only (children stay clean). */
  pageFilter?: string;
  pageOpacity?: number;
  ease?: (t: number) => number;
  children?: React.ReactNode;
}> = ({ src, pageW, pageH, keys, cam, bg = "transparent", pageFilter, pageOpacity = 1, ease, children }) => {
  const frame = useCurrentFrame();
  // The frame's own size, so the same camera works in the wide film and the tall one.
  const { width: W, height: H } = useVideoConfig();
  const c = cam ?? camAt(keys!, frame, ease);
  return (
    <AbsoluteFill style={{ overflow: "hidden", backgroundColor: bg }}>
      <div style={{ position: "absolute", inset: 0, perspective: `${c.persp * c.zoom}px`, perspectiveOrigin: `${W / 2}px ${H / 2}px` }}>
        <div
          style={{
            position: "absolute", width: pageW, height: pageH, zoom: c.zoom,
            transform: `translate(${W / 2 / c.zoom - c.cx}px, ${H / 2 / c.zoom - c.cy}px) rotateY(${c.rotY}deg) rotateX(${c.rotX}deg) rotateZ(${c.rotZ}deg)`,
            transformOrigin: `${c.cx}px ${c.cy}px`, transformStyle: "preserve-3d",
          }}
        >
          {src && <Img src={staticFile(src)} style={{ position: "absolute", width: pageW, height: pageH, filter: pageFilter, opacity: pageOpacity }} />}
          {children}
        </div>
      </div>
    </AbsoluteFill>
  );
};
