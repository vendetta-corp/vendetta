// What every film is made of: the captures by slug, the device frames, the stage with
// its caption bar, and a timeline of shots joined by cuts. Nothing here draws product UI.
import React from "react";
import { AbsoluteFill, Freeze, Img, OffthreadVideo, Sequence, continueRender, delayRender, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import "../../../shared/product-tokens.css";
import sources from "./sources.json";
import { type Crop, type Item, type Kind, type Shot, type Title, FPS, clipTime } from "./shots";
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
/** A capture by its exact slug. */
export function source(slug: string): Source {
  const found = ALL[slug];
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

const chrome = (kind: Kind, w: number, native = false) => {
  // An iPhone capture has its own rounded corners, status bar, and home indicator: the bezel follows that shape and adds nothing.
  if (kind === "phone" && native) return { pad: Math.round(w * 0.02), top: Math.round(w * 0.02), radius: Math.round(w * 0.158) };
  if (kind === "phone") return { pad: Math.round(w * 0.032), top: Math.round(w * 0.032), radius: Math.round(w * 0.135) };
  if (kind === "bare") return { pad: 0, top: 0, radius: 10 };
  return { pad: 0, top: Math.round(Math.min(46, Math.max(26, w * 0.034))), radius: 10 };
};
/** The outer size of a framed capture `w` wide. */
export function deviceSize(slug: string, w: number, kind?: Kind, crop?: Crop) {
  const s = source(slug);
  const k = kind ?? kindOf(s);
  const c = chrome(k, w, s.surface === "iphone");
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
  const c = chrome(k, w, s.surface === "iphone");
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
      <div style={{ width: w, height: h, boxSizing: "border-box", padding: c.pad, borderRadius: c.radius, background: s.surface === "iphone" ? "#000" : "var(--color-paper-3)", boxShadow: "inset 0 0 0 2px var(--color-rule-2)" }}>{screen}</div>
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

const isPhone = (item: Item) => (item.kind ?? kindOf(source(item.slug))) === "phone";
/** A phone, or something that stands like one, alone in a wide film: it gets the frame's height and the caption sits beside it. */
export const standsAlone = (shot: Shot, tall: boolean) =>
  !tall && !shot.title && ((shot.layout === "beside" && shot.items?.length === 2) || (shot.layout !== "desk" && shot.items?.length === 1 && !shot.items[0].zoom && (isPhone(shot.items[0]) || shot.items[0].side === true)));

export const CAPTION_BAR = 150;
export const CAPTION_BAR_TALL = 260;

const Caption: React.FC<{ text: string; size: number; fresh: boolean }> = ({ text, size, fresh }) => {
  const frame = useCurrentFrame();
  return <div style={{ fontFamily: SANS, fontWeight: 500, fontSize: size, lineHeight: 1.12, letterSpacing: "-0.015em", color: "var(--color-ink)", opacity: fresh ? Math.min(1, (frame + 1) / 6) : 1 }}>{text}</div>;
};

/** One shot: its captures laid out for the frame, pushed in slowly, with its caption. `fresh` is false when the shot before had the same caption. */
const ShotView: React.FC<{ shot: Shot; w: number; h: number; fresh: boolean }> = ({ shot, w, h: full, fresh }) => {
  const frame = useCurrentFrame();
  const t = frame / FPS;
  const tall = full > w;
  const items = (tall && shot.vertical) || shot.items || [];
  const scale = (shot.cam ?? 1) * (1 + ((shot.push ?? 0.02) * frame) / (shot.dur * FPS));
  const origin = `${(shot.origin?.[0] ?? 0.5) * 100}% ${(shot.origin?.[1] ?? 0.5) * 100}%`;
  if (shot.title) return <TitleCard title={shot.title} tall={tall} />;
  const dev = (item: Item, width: number, crop = item.crop) => <Device slug={item.slug} at={clipTime(item, t)} w={width} kind={item.kind} crop={crop} label={item.label} />;

  if (standsAlone(shot, tall)) {
    // The phone whole at the left; beside it the caption and, under that, part of the same screen again, larger.
    const item = items[0];
    const side = 112;
    const phone = deviceSize(item.slug, fitWidth(item.slug, w * 0.4, full * 0.88, item.kind, item.crop), item.kind, item.crop);
    const columnW = w - 2 * side - phone.w - 88;
    const d = item.detail;
    const src = source(item.slug);
    const lines = shot.caption ? Math.ceil((shot.caption.length * 68 * 0.5) / columnW) : 0;
    const detailH = d ? Math.min(phone.h - lines * 76 - 56, (columnW * src.height * d[3]) / (src.width * d[2])) : 0;
    const detailW = d ? (detailH * src.width * d[2]) / (src.height * d[3]) : 0;
    return (
      <AbsoluteFill style={{ flexDirection: "row", alignItems: "center", paddingLeft: side, gap: 88 }}>
        <div style={{ flex: "none", scale: String(scale), transformOrigin: "50% 50%" }}>{dev(item, phone.w)}</div>
        <div style={{ width: columnW, display: "flex", flexDirection: "column", gap: 56 }}>
          {shot.caption && <Caption text={shot.caption} size={68} fresh={fresh} />}
          {items[1] && dev(items[1], fitWidth(items[1].slug, columnW, phone.h - lines * 76 - 56, items[1].kind, items[1].crop))}
          {d && (
            <div style={{ width: detailW, height: detailH, borderRadius: 10, overflow: "hidden", boxShadow: "0 0 0 1px var(--color-rule-2)", position: "relative", background: "var(--color-paper-2)" }}>
              <div style={{ position: "absolute", width: detailW / d[2], height: detailH / d[3], left: (-d[0] * detailW) / d[2], top: (-d[1] * detailH) / d[3], scale: String(scale), transformOrigin: `${(d[0] + d[2] / 2) * 100}% ${(d[1] + d[3] / 2) * 100}%` }}>
                <Media slug={item.slug} at={clipTime(item, t)} />
              </div>
            </div>
          )}
        </div>
      </AbsoluteFill>
    );
  }

  const bar = shot.caption || tall ? (tall ? CAPTION_BAR_TALL : CAPTION_BAR) : 0;
  const h = full - bar;
  const under = (stage: React.ReactNode) => (
    <AbsoluteFill>
      <div style={{ position: "absolute", left: 0, right: 0, top: 0, height: h, overflow: "hidden" }}>{stage}</div>
      {bar > 0 && (
        <div style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: bar, boxSizing: "border-box", display: "flex", alignItems: "center", padding: tall ? "0 56px" : `0 ${Math.round(w * 0.05)}px` }}>
          {shot.caption && <Caption text={shot.caption} size={tall ? 60 : 64} fresh={fresh} />}
        </div>
      )}
    </AbsoluteFill>
  );

  if (shot.layout === "desk" && !tall && items.length === 2) {
    // The wide capture as large as the stage allows on the left, the phone flat on the right; nothing in the outer 4%.
    const mx = Math.round(w * 0.042);
    const my = Math.round(full * 0.045);
    const phoneW = fitWidth(items[1].slug, w * 0.23, h - 2 * my, items[1].kind);
    const phone = deviceSize(items[1].slug, phoneW, items[1].kind);
    const deskW = fitWidth(items[0].slug, w - 2 * mx - 56 - phoneW, h - 2 * my, items[0].kind, items[0].crop);
    const desk = deviceSize(items[0].slug, deskW, items[0].kind, items[0].crop);
    const left = (w - deskW - phoneW - 56) / 2;
    return under(
      <AbsoluteFill style={{ scale: String(scale), transformOrigin: origin }}>
        <div style={{ position: "absolute", left, top: (h - desk.h) / 2 }}>{dev(items[0], deskW)}</div>
        <div style={{ position: "absolute", left: left + deskW + 56, top: (h - phone.h) / 2 }}>{dev(items[1], phoneW)}</div>
      </AbsoluteFill>,
    );
  }

  const margin = tall ? 44 : 36;
  const gap = tall ? 40 : 36;
  const boxW = w - 2 * margin;
  const boxH = h - 2 * margin;

  if (!tall && items.length === 1 && items[0].zoom) {
    const item = items[0];
    const fit = deviceSize(item.slug, fitWidth(item.slug, boxW, boxH, item.kind, item.crop), item.kind, item.crop);
    const big = deviceSize(item.slug, Math.round(fit.w * item.zoom!), item.kind, item.crop);
    return under(
      <AbsoluteFill style={{ scale: String(scale), transformOrigin: origin }}>
        <div style={{ position: "absolute", left: (w - big.w) / 2, top: margin - (big.h - fit.h) * (item.focus ?? 0.5) }}>{dev(item, big.w)}</div>
      </AbsoluteFill>,
    );
  }
  if (!tall && items.length === 1) {
    // A wide capture alone spans nine tenths of the frame; when it is taller than the stage, the part `focus` names shows.
    const item = items[0];
    const base = item.crop ?? [0, 0, 1, 1];
    const width = Math.min(Math.round(w * 0.9), fitWidth(item.slug, w * 0.9, 100000, item.kind, base));
    const whole = deviceSize(item.slug, width, item.kind, base);
    const chromeH = whole.h - Math.round((width * source(item.slug).height * base[3]) / (source(item.slug).width * base[2]));
    const keep = Math.min(1, (boxH - chromeH) / (whole.h - chromeH));
    const crop: Crop = [base[0], base[1] + (item.focus ?? 0) * (1 - keep) * base[3], base[2], base[3] * keep];
    return under(
      <AbsoluteFill style={{ alignItems: "center", justifyContent: "center", scale: String(scale), transformOrigin: origin }}>{dev(item, width, crop)}</AbsoluteFill>,
    );
  }

  if (tall && items.length === 3 && !isPhone(items[0]) && isPhone(items[1]) && !isPhone(items[2])) {
    // Three screens in a tall film: the last across the bottom, the first beside the phone above it.
    const below = deviceSize(items[2].slug, boxW, items[2].kind, items[2].crop);
    const rowH = boxH - below.h - gap;
    const phone = deviceSize(items[1].slug, fitWidth(items[1].slug, boxW * 0.42, rowH, items[1].kind), items[1].kind);
    const first = deviceSize(items[0].slug, fitWidth(items[0].slug, boxW - phone.w - gap, rowH, items[0].kind, items[0].crop), items[0].kind, items[0].crop);
    return under(
      <AbsoluteFill style={{ flexDirection: "column", alignItems: "center", justifyContent: "center", gap, scale: String(scale), transformOrigin: origin }}>
        <div style={{ display: "flex", gap, alignItems: "center" }}>
          {dev(items[0], first.w)}
          {dev(items[1], phone.w)}
        </div>
        {dev(items[2], below.w)}
      </AbsoluteFill>,
    );
  }

  let sizes: { w: number; h: number }[];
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
  return under(
    <AbsoluteFill style={{ flexDirection: tall ? "column" : "row", alignItems: "center", justifyContent: "center", gap, scale: String(scale), transformOrigin: origin }}>
      {items.map((item, i) => (
        <div key={i} style={{ flex: "none" }}>{dev(item, sizes[i].w)}</div>
      ))}
    </AbsoluteFill>,
  );
};

/** A film: its shots end to end with cuts between. A loop's last frames dissolve into its first. */
export const Timeline: React.FC<{ shots: Shot[]; loop?: boolean }> = ({ shots, loop }) => {
  const frame = useCurrentFrame();
  const { width, height, durationInFrames } = useVideoConfig();
  const TAIL = 10;
  let at = 0;
  return (
    <AbsoluteFill style={{ background: "var(--color-paper)" }}>
      {shots.map((shot, i) => {
        const from = Math.round(at * FPS);
        at += shot.dur;
        return (
          <Sequence key={i} from={from} durationInFrames={Math.round(at * FPS) - from} name={shot.caption ?? shot.title?.headline ?? `shot ${i}`}>
            <ShotView shot={shot} w={width} h={height} fresh={i === 0 || shots[i - 1].caption !== shot.caption} />
          </Sequence>
        );
      })}
      {loop && frame >= durationInFrames - TAIL && (
        <AbsoluteFill style={{ background: "var(--color-paper)", opacity: (frame - (durationInFrames - TAIL) + 1) / (TAIL + 1) }}>
          <Freeze frame={0}>
            <ShotView shot={shots[0]} w={width} h={height} fresh={false} />
          </Freeze>
        </AbsoluteFill>
      )}
    </AbsoluteFill>
  );
};
