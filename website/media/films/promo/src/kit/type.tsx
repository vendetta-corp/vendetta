// The films' type that is not a Caption: lines that arrive word by word, and the blur a fast move leaves.
import React from "react";
import { C, EASE, SANS, ramp } from "../lib/look";

/** Lines of type that arrive word by word on the caption's curve (rise, unblur, fade) and leave in 8 frames. */
export const Lines: React.FC<{ lines: string[]; from: number; to: number; frame: number; size: number; step?: number; color?: string; centre?: boolean }> = ({ lines, from, to, frame, size, step = 3, color = C.ink, centre }) => {
  let n = 0;
  const out = 1 - ramp(frame, to - 8, to, EASE.inOut);
  return (
    <div style={{ fontFamily: SANS, fontWeight: 640, fontSize: size, lineHeight: 1.14, letterSpacing: "-0.034em", color, opacity: out, whiteSpace: "nowrap", textAlign: centre ? "center" : undefined }}>
      {lines.map((line, li) => (
        <div key={li}>
          {line.split(" ").map((word, wi, all) => {
            const t = ramp(frame, from + n * step, from + n * step + 14);
            n++;
            return (
              <span key={wi} style={{ display: "inline-block", whiteSpace: "pre", opacity: t, transform: `translateY(${((1 - t) * 0.38).toFixed(3)}em)`, filter: t < 1 ? `blur(${((1 - t) * 14).toFixed(1)}px)` : undefined }}>
                {word + (wi === all.length - 1 ? "" : " ")}
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
};

/** Two tiers of lines: the point, and what follows from it in the secondary ink. */
export interface Say { lines: string[]; sub?: string[] }
/** The words as one text (the .srt): the two tiers on two lines. */
export const sayText = (s: Say) => [s.lines.join(" "), ...(s.sub ? [s.sub.join(" ")] : [])].join("\n");
export const SayLines: React.FC<{ say: Say; from: number; to: number; frame: number; size: number; subSize: number; step?: number; centre?: boolean; gap?: number }> = ({ say, from, to, frame, size, subSize, step, centre, gap = 26 }) => (
  <>
    <Lines frame={frame} lines={say.lines} from={from} to={to} size={size} step={step} centre={centre} />
    {say.sub && (
      <>
        <div style={{ height: gap }} />
        <Lines frame={frame} lines={say.sub} from={from + 6 + say.lines.join(" ").split(" ").length * (step ?? 3)} to={to} size={subSize} step={step} color={C.ink2} centre={centre} />
      </>
    )}
  </>
);

/** Directional blur by screen speed (px per frame); off when nothing moves fast. */
export const SpeedBlur: React.FC<{ vx: number; vy?: number; amount: number; max: number; children: React.ReactNode }> = ({ vx, vy = 0, amount, max, children }) => {
  const id = `kit-speed-${React.useId().replace(/[^a-zA-Z0-9]/g, "")}`;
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
