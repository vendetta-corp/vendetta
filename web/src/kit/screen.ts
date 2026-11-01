// Terminal screens as `screens` sends them: rows of styled runs, drawn in a
// palette that suits the theme. A screen is untrusted output: only its text is
// shown, and only colors this module recognizes reach a style.
import { arr, bool, num, obj, str } from "./models";
import type * as Wire from "./wire";

export type Screen = Wire.Screen;
export type ScreenRun = Wire.ScreenRun;

export interface TermPalette {
  /** The default background and text. */
  bg: string;
  fg: string;
  /** Colors "0" to "15": black, red, green, yellow, blue, magenta, cyan, white, then their bright forms. */
  ansi: string[];
}

/** Lumen's terminals: a deep violet ground at night, a near-white sheet by day, both with the theme's hues. */
export const PALETTES: Record<"dark" | "light", TermPalette> = {
  dark: {
    bg: "#0b0c0e",
    fg: "#dcdde1",
    ansi: ["#2d2c37", "#ed7477", "#6fc884", "#e8be62", "#6fa7ee", "#ca91e3", "#5dcbd1", "#c4c3cd", "#71707d", "#ff8a8c", "#89e29d", "#f6d476", "#8dc1ff", "#e2acfa", "#82e0e5", "#f1f1f8"],
  },
  light: {
    bg: "#fcfcfd",
    fg: "#1a1b1f",
    ansi: ["#21202b", "#b63039", "#137738", "#9d6800", "#2a5fb7", "#843fa0", "#007984", "#71707d", "#555460", "#cb454a", "#2d8949", "#b37903", "#3f75ce", "#9a55b7", "#008b96", "#9896a4"],
  },
};

function parseRun(value: unknown): ScreenRun | undefined {
  const v = obj(value);
  const t = str(v.t);
  if (t === undefined) return undefined;
  const run: ScreenRun = { t };
  const fg = str(v.fg);
  const bg = str(v.bg);
  if (fg) run.fg = fg;
  if (bg) run.bg = bg;
  for (const flag of ["b", "d", "i", "u", "v"] as const) if (bool(v[flag])) run[flag] = true;
  return run;
}

/** The `screens` reply: one entry per chat asked about. */
export function parseScreens(value: unknown): Screen[] | undefined {
  const v = obj(value);
  if (!Array.isArray(v.screens)) return undefined;
  return v.screens.flatMap((value) => {
    const s = obj(value);
    const topic = str(s.topic);
    if (!topic) return [];
    const screen: Screen = { topic };
    const hash = str(s.hash);
    if (hash) screen.hash = hash;
    const cols = num(s.cols);
    const rows = num(s.rows);
    if (cols && cols > 0) screen.cols = cols;
    if (rows && rows > 0) screen.rows = rows;
    if (Array.isArray(s.lines)) screen.lines = s.lines.map((line) => arr(line).flatMap((run) => parseRun(run) ?? []));
    const unavailable = str(s.unavailable);
    if (unavailable) screen.unavailable = unavailable;
    return [screen];
  });
}

/** `#rrggbb`, lowercased, or nothing for anything else. */
export function hexColor(value: string | undefined): string | undefined {
  return value && /^#[0-9a-fA-F]{6}$/.test(value) ? value.toLowerCase() : undefined;
}

/** A run's color in this palette: "0" to "15" from it, `#rrggbb` as sent, anything else the default. */
export function paletteColor(value: string | undefined, palette: TermPalette): string | undefined {
  if (value === undefined) return undefined;
  if (/^([0-9]|1[0-5])$/.test(value)) return palette.ansi[Number(value)];
  return hexColor(value);
}

function rgb(hex: string): [number, number, number] {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/** WCAG relative luminance. */
export function luminance(hex: string): number {
  const [r, g, b] = rgb(hex).map((c) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast ratio, 1 to 21. */
export function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** `a` moved `t` of the way to `b`. */
export function mix(a: string, b: string, t: number): string {
  const [x, y] = [rgb(a), rgb(b)];
  return "#" + x.map((c, i) => Math.round(c + (y[i] - c) * t).toString(16).padStart(2, "0")).join("");
}

/** Text at least this readable on the terminal's own ground; programs pick colors for some other theme. */
export const MIN_CONTRAST = 3;

/** A foreground nudged toward `toward` until it reads on `ground`. */
function readable(color: string, ground: string, toward: string): string {
  let shown = color;
  for (let t = 0.15; contrast(shown, ground) < MIN_CONTRAST && t <= 1; t += 0.15) shown = mix(color, toward, t);
  return shown;
}

export interface RunStyle {
  color?: string;
  backgroundColor?: string;
  fontWeight?: number;
  fontStyle?: "italic";
  textDecoration?: "underline";
}

/**
 * How a run looks in this palette: inverse swaps its colors (the defaults
 * standing in for missing ones), dim fades its text toward its ground, and
 * colors that would not read on the theme's ground are brought closer to its text.
 */
export function runStyle(run: ScreenRun, palette: TermPalette): RunStyle {
  let fg = paletteColor(run.fg, palette);
  let bg = paletteColor(run.bg, palette);
  if (run.v) [fg, bg] = [bg ?? palette.bg, fg ?? palette.fg];
  if (fg && !bg) fg = readable(fg, palette.bg, palette.fg);
  if (!fg && bg && contrast(palette.fg, bg) < MIN_CONTRAST) fg = contrast(palette.bg, bg) > contrast(palette.fg, bg) ? palette.bg : palette.fg;
  if (run.d) fg = mix(fg ?? palette.fg, bg ?? palette.bg, 0.45);
  const style: RunStyle = {};
  if (fg && fg !== palette.fg) style.color = fg;
  if (bg && bg !== palette.bg) style.backgroundColor = bg;
  if (run.b) style.fontWeight = 700;
  if (run.i) style.fontStyle = "italic";
  if (run.u) style.textDecoration = "underline";
  return style;
}

/** The font size, in pixels, at which `cols` monospace columns fill `width`; `advance` is a character's width per pixel of size. */
export function fontFor(cols: number, width: number, advance = 0.6): number {
  return width / (Math.max(1, cols) * advance);
}
