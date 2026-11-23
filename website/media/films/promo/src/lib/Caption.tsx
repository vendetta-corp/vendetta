// Screen-space captions in the product's type: IBM Plex Sans 500, 60 px, one line, word by word.
import React from "react";
import { useCurrentFrame } from "remotion";
import { C, EASE, SANS, ramp } from "./look";
import type { Span } from "../timeline";

/**
 * A caption that arrives word by word (rise, unblur, fade on one curve, 3 frames apart)
 * and leaves in 8 frames. `at` are frames of the enclosing shot.
 */
export const Caption: React.FC<{
  text: string;
  at: Span;
  size?: number;
  bottom?: number;
  top?: number;
  left?: number;
  align?: "center" | "left";
  color?: string;
  /** A dark band behind the words, for captions over bright or busy UI. */
  scrim?: boolean;
  maxWidth?: number;
}> = ({ text, at, size = 60, bottom = 84, top, left, align = "center", color = C.ink, scrim = true, maxWidth = 1500 }) => {
  const frame = useCurrentFrame();
  if (frame < at.from - 1 || frame > at.to) return null;
  const out = 1 - ramp(frame, at.to - 8, at.to, EASE.inOut);
  const words = text.split(" ");
  return (
    <div style={{ position: "absolute", left: left ?? 0, right: left === undefined ? 0 : undefined, top, bottom: top === undefined ? bottom : undefined, display: "flex", justifyContent: align === "center" ? "center" : "flex-start", pointerEvents: "none", opacity: out }}>
      <div
        style={{
          maxWidth, fontFamily: SANS, fontWeight: 500, fontSize: size, lineHeight: 1.16, letterSpacing: "-0.015em", color, textAlign: align,
          padding: scrim ? `${size * 0.22}px ${size * 0.5}px ${size * 0.28}px` : 0,
          borderRadius: 8,
          background: scrim ? `rgba(11,11,13,${0.78 * ramp(frame, at.from, at.from + 8)})` : undefined,
          boxShadow: scrim ? `0 0 0 1px rgba(255,255,255,${0.07 * ramp(frame, at.from, at.from + 8)})` : undefined,
        }}
      >
        {words.map((word, i) => {
          const t = ramp(frame, at.from + i * 3, at.from + i * 3 + 14);
          return (
            <span key={i} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${(1 - t) * 0.38}em)`, filter: t < 1 ? `blur(${(1 - t) * 14}px)` : undefined }}>
              {word + (i < words.length - 1 ? " " : "")}
            </span>
          );
        })}
      </div>
    </div>
  );
};
