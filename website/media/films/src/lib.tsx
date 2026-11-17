// What every film is made of: the captures by slug, the device frames, the stage with
// its caption bar, and a timeline of shots joined by cuts. Nothing here draws product UI.
import React from "react";
import { AbsoluteFill, Freeze, Img, OffthreadVideo, Sequence, continueRender, delayRender, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import "../../../shared/product-tokens.css";
import sources from "./sources.json";
import { type Crop, type Item, type Kind, type Shot, type Title, FPS, captions, clipTime } from "./shots";
export * from "./shots";


// MARK: Fonts, from shared/fonts (copied to public/fonts by render.ts)

const FACES: [string, string, string][] = [
  ["IBM Plex Sans", "400", "ibm-plex-sans-latin-400-normal.woff2"],
  ["IBM Plex Sans", "500", "ibm-plex-sans-latin-500-normal.woff2"],
  ["JetBrains Mono", "400", "jetbrains-mono-latin-400-normal.woff2"],
];
if (typeof document !== "undefined") {
  document.documentElement.dataset.mode = "dark";
  const handle = delayRender("fonts");
  Promise.all(
    FACES.map(async ([family, weight, file]) => {
      const face = new FontFace(family, `url(${staticFile(`fonts/${file}`)})`, { weight });
      document.fonts.add(await face.load());
    }),
  ).then(() => continueRender(handle));
}
export const SANS = '"IBM Plex Sans", sans-serif';
export const MONO = '"JetBrains Mono", monospace';

// MARK: Captures

export interface Source {
  slug: string;
  kind: "clip" | "still" | "film";
  surface: string;
  file: string;
  width: number;
  height: number;
  seconds?: number;
  marks?: Record<string, number>;
  edge?: string;
}
const ALL = sources as Record<string, Source>;
/** A capture by slug. A phone slug without `-web` is the iPhone take when there is one, else the web client at phone width. */
export function source(slug: string): Source {
  const found = ALL[slug] ?? ALL[`${slug}-web`];
  if (!found) throw new Error(`no capture ${slug}`);
  return found;
}
export const mark = (slug: string, name: string): number => {
  const at = source(slug).marks?.[name];
  if (at === undefined) throw new Error(`${slug} has no mark ${name}`);
  return at;
};

/** One capture at a moment of its own time, filling its box. */
export const Media: React.FC<{ slug: string; at: number }> = ({ slug, at }) => {
  const s = source(slug);
  const fill: React.CSSProperties = { width: "100%", height: "100%", display: "block", objectFit: "cover" };
  if (s.kind === "still") return <Img src={staticFile(s.file)} style={fill} />;
  const last = Math.max(0, Math.round((s.seconds ?? 0) * FPS) - 2);
  return (
    <Freeze frame={Math.min(last, Math.max(0, Math.round(at * FPS)))}>
      <OffthreadVideo src={staticFile(s.file)} muted style={fill} />
    </Freeze>
  );
};

// MARK: Device frames: neutral, flat, no marks of any maker

const kindOf = (s: Source): Kind => (s.surface === "terminal" ? "terminal" : s.surface === "iphone" || s.surface === "web-phone" ? "phone" : s.surface === "web" ? "browser" : "bare");

const chrome = (kind: Kind, w: number) => {
  if (kind === "phone") return { pad: Math.round(w * 0.032), top: Math.round(w * 0.032), radius: Math.round(w * 0.135) };
  if (kind === "bare") return { pad: 0, top: 0, radius: 10 };
  return { pad: 0, top: Math.round(Math.min(46, Math.max(26, w * 0.034))), radius: 10 };
};
/** The outer size of a framed capture `w` wide. */
export function deviceSize(slug: string, w: number, kind?: Kind, crop?: Crop) {
  const s = source(slug);
  const k = kind ?? kindOf(s);
  const c = chrome(k, w);
  const aspect = (s.height * (crop?.[3] ?? 1)) / (s.width * (crop?.[2] ?? 1));
  return { w, h: Math.round((w - 2 * c.pad) * aspect + c.top + c.pad) };
}
/** The widest a framed capture can be inside a box. */
export function fitWidth(slug: string, maxW: number, maxH: number, kind?: Kind, crop?: Crop) {
  const probe = deviceSize(slug, 1000, kind, crop);
  return Math.floor(Math.min(maxW, (maxH * 1000) / probe.h));
}

const Dots: React.FC<{ size: number }> = ({ size }) => (
  <div style={{ display: "flex", gap: size * 0.7, marginLeft: size * 1.4 }}>
    {[0, 1, 2].map((i) => (
      <div key={i} style={{ width: size, height: size, borderRadius: size, background: "var(--color-rule-2)" }} />
    ))}
  </div>
);

export const Device: React.FC<{ slug: string; at: number; w: number; kind?: Kind; crop?: Crop; label?: string }> = ({ slug, at, w, kind, crop, label }) => {
  const s = source(slug);
  const k = kind ?? kindOf(s);
  const c = chrome(k, w);
  const { h } = deviceSize(slug, w, k, crop);
  const innerW = w - 2 * c.pad;
  const innerH = h - c.top - c.pad;
  const [cx, cy, cw, ch] = crop ?? [0, 0, 1, 1];
  const screen = (
    <div style={{ width: innerW, height: innerH, overflow: "hidden", position: "relative", borderRadius: k === "phone" ? c.radius - c.pad : 0, background: "var(--color-terminal)" }}>
      <div style={{ position: "absolute", width: innerW / cw, height: innerH / ch, left: (-cx * innerW) / cw, top: (-cy * innerH) / ch }}>
        <Media slug={slug} at={at} />
      </div>
    </div>
  );
  if (k === "phone")
    return (
      <div style={{ width: w, height: h, boxSizing: "border-box", padding: c.pad, borderRadius: c.radius, background: "var(--color-paper-3)", boxShadow: "inset 0 0 0 2px var(--color-rule-2)" }}>{screen}</div>
    );
  return (
    <div style={{ width: w, height: h, borderRadius: c.radius, overflow: "hidden", background: k === "terminal" ? (s.edge ?? "var(--color-terminal)") : "var(--color-paper-2)", boxShadow: "0 0 0 1px var(--color-rule-2)", position: "relative" }}>
      {c.top > 0 && (
        <div style={{ height: c.top, display: "flex", alignItems: "center", gap: c.top * 0.5, borderBottom: "1px solid var(--color-rule)", boxSizing: "border-box" }}>
          <Dots size={Math.round(c.top * 0.26)} />
          {k === "browser" ? (
            <div style={{ flex: 1, maxWidth: "46%", height: c.top * 0.52, margin: "0 auto", translate: `-${c.top}px 0`, borderRadius: 6, background: "var(--color-paper-3)" }} />
          ) : (
            <div style={{ fontFamily: MONO, fontSize: c.top * 0.4, color: "var(--color-muted)" }}>{label ?? ""}</div>
          )}
        </div>
      )}
      {screen}
    </div>
  );
};

// MARK: Shots

export const Wordmark: React.FC<{ height: number }> = ({ height }) => (
  <svg viewBox="0 0 98 64" height={height} width={(height * 98) / 64}>
    <path fill="#edeef0" d="M4 14h10.5L22 39.5 29.5 14H40L28 50H16Z" />
    <path fill="#edeef0" d="M42 14h33v9H63v27H54V23H42Z" />
    <rect fill="#ff4d5e" x="78" y="45" width="18" height="5" />
  </svg>
);

const TitleCard: React.FC<{ title: Title; tall: boolean }> = ({ title, tall }) => {
  const { width } = useVideoConfig();
  const size = tall ? 76 : 84;
  return (
    <AbsoluteFill style={{ justifyContent: "center", padding: tall ? 80 : 200, gap: 36 }}>
      <Wordmark height={tall ? 110 : 120} />
      <div style={{ fontFamily: SANS, fontWeight: 500, fontSize: size, lineHeight: 1.05, letterSpacing: "-0.02em", color: "var(--color-ink)", maxWidth: width * 0.8, whiteSpace: "pre-line" }}>{tall ? title.headline.replace("\n", " ") : title.headline}</div>
      {title.lines?.map((line) => (
        <div key={line} style={{ fontFamily: SANS, fontSize: 44, lineHeight: 1.3, color: "var(--color-ink-2)" }}>{line}</div>
      ))}
      {title.mono && <div style={{ fontFamily: MONO, fontSize: 40, color: "var(--color-muted)" }}>{title.mono}</div>}
    </AbsoluteFill>
  );
};

/** The captures of one shot, laid out in a row (or a column when the film is tall), pushed in slowly. */
const ShotView: React.FC<{ shot: Shot; w: number; h: number }> = ({ shot, w, h }) => {
  const frame = useCurrentFrame();
  const t = frame / FPS;
  const tall = h > w;
  const items = (tall && shot.vertical) || shot.items || [];
  const scale = (shot.cam ?? 1) * (1 + ((shot.push ?? 0.02) * frame) / (shot.dur * FPS));
  const origin = `${(shot.origin?.[0] ?? 0.5) * 100}% ${(shot.origin?.[1] ?? 0.5) * 100}%`;
  if (shot.title) return <TitleCard title={shot.title} tall={tall} />;
  if (shot.layout === "desk" && !tall && items.length === 2) {
    // The wide capture as large as the stage allows on the left, the phone flat on the right, both on one baseline of margins.
    const m = 56;
    const phoneW = fitWidth(items[1].slug, w * 0.23, h - 2 * m, items[1].kind);
    const phone = deviceSize(items[1].slug, phoneW, items[1].kind);
    const deskW = fitWidth(items[0].slug, w - 3 * m - phoneW, h - 2 * m, items[0].kind, items[0].crop);
    const desk = deviceSize(items[0].slug, deskW, items[0].kind, items[0].crop);
    const left = (w - deskW - phoneW - m) / 2;
    return (
      <AbsoluteFill style={{ overflow: "hidden" }}>
        <AbsoluteFill style={{ scale: String(scale), transformOrigin: origin }}>
          <div style={{ position: "absolute", left, top: (h - desk.h) / 2 }}>
            <Device slug={items[0].slug} at={clipTime(items[0], t)} w={deskW} kind={items[0].kind} crop={items[0].crop} label={items[0].label} />
          </div>
          <div style={{ position: "absolute", left: left + deskW + m, top: (h - phone.h) / 2 }}>
            <Device slug={items[1].slug} at={clipTime(items[1], t)} w={phoneW} kind={items[1].kind} />
          </div>
        </AbsoluteFill>
      </AbsoluteFill>
    );
  }
  const isPhone = (item: Item) => (item.kind ?? kindOf(source(item.slug))) === "phone";
  const margin = tall ? 44 : 40;
  const gap = tall ? 40 : 56;
  const boxW = w - 2 * margin;
  const boxH = h - 2 * margin;
  // Every capture as wide as it can be at one shared height (row) or width (column), then all scaled to fit.
  let sizes: { w: number; h: number }[];
  if (tall && items.length === 3 && !isPhone(items[0]) && isPhone(items[1]) && !isPhone(items[2])) {
    // Three screens in a tall film: the last across the bottom, the first beside the phone above it.
    const below = deviceSize(items[2].slug, boxW, items[2].kind, items[2].crop);
    const rowH = boxH - below.h - gap;
    const phone = deviceSize(items[1].slug, fitWidth(items[1].slug, boxW * 0.42, rowH, items[1].kind), items[1].kind);
    const first = deviceSize(items[0].slug, fitWidth(items[0].slug, boxW - phone.w - gap, rowH, items[0].kind, items[0].crop), items[0].kind, items[0].crop);
    const dev = (i: number, w: number) => <Device slug={items[i].slug} at={clipTime(items[i], t)} w={w} kind={items[i].kind} crop={items[i].crop} label={items[i].label} />;
    return (
      <AbsoluteFill style={{ overflow: "hidden" }}>
        <AbsoluteFill style={{ flexDirection: "column", alignItems: "center", justifyContent: "center", gap, scale: String(scale), transformOrigin: origin }}>
          <div style={{ display: "flex", gap, alignItems: "center" }}>
            {dev(0, first.w)}
            {dev(1, phone.w)}
          </div>
          {dev(2, below.w)}
        </AbsoluteFill>
      </AbsoluteFill>
    );
  }
  if (tall) {
    // Wide captures take the width; phones share the height that is left.
    const wide = items.map((item) => (isPhone(item) ? null : deviceSize(item.slug, fitWidth(item.slug, boxW, boxH, item.kind, item.crop), item.kind, item.crop)));
    const phones = items.filter(isPhone).length;
    const left = boxH - wide.reduce((sum, s) => sum + (s ? s.h + gap : 0), 0) - gap * Math.max(0, phones - 1);
    sizes = items.map((item, i) => wide[i] ?? deviceSize(item.slug, fitWidth(item.slug, boxW * 0.82, left / phones, item.kind, item.crop), item.kind, item.crop));
  } else {
    sizes = items.map((item) => deviceSize(item.slug, fitWidth(item.slug, boxW, boxH, item.kind, item.crop), item.kind, item.crop));
  }
  const along = sizes.reduce((sum, s) => sum + (tall ? s.h : s.w), 0) + gap * (items.length - 1);
  const room = tall ? boxH : boxW;
  if (along > room) {
    const k = (room - gap * (items.length - 1)) / (along - gap * (items.length - 1));
    sizes = items.map((item, i) => deviceSize(item.slug, Math.floor(sizes[i].w * k), item.kind, item.crop));
  }
  return (
    <AbsoluteFill style={{ overflow: "hidden" }}>
      <AbsoluteFill style={{ flexDirection: tall ? "column" : "row", alignItems: "center", justifyContent: "center", gap, scale: String(scale), transformOrigin: origin }}>
        {items.map((item, i) => {
          const zoom = tall ? 1 : (item.zoom ?? 1);
          const size = deviceSize(item.slug, Math.round(sizes[i].w * zoom), item.kind, item.crop);
          const over = size.h - sizes[i].h;
          return (
            <div key={i} style={{ width: size.w, height: sizes[i].h, flex: "none", position: "relative" }}>
              <div style={{ position: "absolute", left: 0, top: -over * (item.focus ?? 0.5) }}>
                <Device slug={item.slug} at={clipTime(item, t)} w={size.w} kind={item.kind} crop={item.crop} label={item.label} />
              </div>
            </div>
          );
        })}
      </AbsoluteFill>
    </AbsoluteFill>
  );
};

export const CAPTION_BAR = 136;
export const CAPTION_BAR_TALL = 260;

const CaptionBar: React.FC<{ shots: Shot[]; height: number; tall: boolean }> = ({ shots, height, tall }) => {
  const frame = useCurrentFrame();
  const now = captions(shots.map((shot) => ({ ...shot, say: undefined }))).find((c) => frame >= Math.round(c.from * FPS) && frame < Math.round(c.to * FPS));
  const age = now ? frame - Math.round(now.from * FPS) : 0;
  return (
    <div style={{ position: "absolute", left: 0, right: 0, bottom: 0, height, boxSizing: "border-box", borderTop: "1px solid var(--color-rule)", background: "var(--color-paper)", display: "flex", alignItems: "center", padding: tall ? "0 56px" : "0 96px" }}>
      <div style={{ fontFamily: SANS, fontWeight: 500, fontSize: tall ? 60 : 52, lineHeight: 1.15, letterSpacing: "-0.01em", color: "var(--color-ink)", opacity: Math.min(1, (age + 1) / 6) }}>{now?.text ?? ""}</div>
    </div>
  );
};

/** A film: its shots end to end with cuts between, and one caption bar under them when any shot has a caption. */
export const Timeline: React.FC<{ shots: Shot[]; loop?: boolean }> = ({ shots, loop }) => {
  const frame = useCurrentFrame();
  const { durationInFrames } = useVideoConfig();
  const TAIL = 10;
  const { width, height } = useVideoConfig();
  const tall = height > width;
  const captioned = shots.some((shot) => shot.caption);
  const bar = captioned ? (tall ? CAPTION_BAR_TALL : CAPTION_BAR) : 0;
  let at = 0;
  return (
    <AbsoluteFill style={{ background: "var(--color-paper)" }}>
      {shots.map((shot, i) => {
        const from = Math.round(at * FPS);
        at += shot.dur;
        return (
          <Sequence key={i} from={from} durationInFrames={Math.round(at * FPS) - from} name={shot.caption ?? shot.title?.headline ?? `shot ${i}`} style={{ height: height - bar }}>
            <ShotView shot={shot} w={width} h={height - bar} />
          </Sequence>
        );
      })}
      {loop && frame >= durationInFrames - TAIL && (
        <AbsoluteFill style={{ height: height - bar, background: "var(--color-paper)", opacity: (frame - (durationInFrames - TAIL) + 1) / (TAIL + 1) }}>
          <Freeze frame={0}>
            <ShotView shot={shots[0]} w={width} h={height - bar} />
          </Freeze>
        </AbsoluteFill>
      )}
      {captioned && <CaptionBar shots={shots} height={bar} tall={tall} />}
    </AbsoluteFill>
  );
};
