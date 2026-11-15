// Colour that means something in the lists: each project's colour, and
// each manager's own, the same on every device (COLOR-DECISIONS.md).
import * as kit from "./rust";
import { type ReceivedShare, groupTitle } from "./sharing";
import type * as Wire from "./wire";

export type ProjectColor = Wire.ProjectColor;

/** `project_colors`' answer: the colours this client can draw, 0 to 11. */
export function parseColors(value: unknown): ProjectColor[] {
  const colors = (value as { colors?: unknown } | null)?.colors;
  return (Array.isArray(colors) ? (colors as Partial<ProjectColor>[]) : []).filter(
    (c): c is ProjectColor => typeof c?.project === "string" && Number.isInteger(c.color) && c.color! >= 0 && c.color! < 12 && (c.person === undefined || typeof c.person === "string"),
  );
}

// MARK: Contrast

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

// MARK: Project colors

/** Projects' colors run 0 to 11. */
export const PROJECT_COLORS = 12;

/** A project's hue in degrees: 45 + 30 × its color. */
export function projectHue(color: number): number {
  return (((45 + 30 * color) % 360) + 360) % 360;
}

/** `#rrggbb` for a hue in degrees, saturation and lightness 0 to 1. */
export function hslHex(h: number, s: number, l: number): string {
  const hue = ((h % 360) + 360) % 360;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1));
  const m = l - c / 2;
  const sector = Math.floor(hue / 60);
  const [r, g, b] = [
    [c, x, 0],
    [x, c, 0],
    [0, c, x],
    [0, x, c],
    [x, 0, c],
    [c, 0, x],
  ][sector];
  return "#" + [r, g, b].map((v) => Math.round((v + m) * 255).toString(16).padStart(2, "0")).join("");
}

/** What each project color is called, by its number, from the kit as iOS names it: amber round to orange. */
export const PROJECT_COLOR_NAMES: readonly string[] = Array.from({ length: PROJECT_COLORS }, (_, color) => kit.projectColorName(color));

/** Project colours read at least this well on the theme's raised paper. */
export const PROJECT_CONTRAST = 4.5;

/**
 * Each theme's project colors: the saturation and lightness they start from,
 * the ground they must read on (the theme's raised paper), and which way the
 * lightness moves until they do.
 */
export const PROJECT_TONES = {
  light: { s: 0.65, l: 0.42, ground: "#f4f5f6", step: -0.01 },
  dark: { s: 0.7, l: 0.62, ground: "#141518", step: 0.01 },
} as const;

const themeColors = new Map<string, string>();

/**
 * A project's color in this theme, `#rrggbb`: its hue at the theme's
 * saturation and lightness, darker on light paper (or lighter on dark) where
 * that hue would not read there, as yellows and greens on a light one.
 */
export function projectColor(color: number, dark: boolean): string {
  const hue = projectHue(color);
  const id = `${hue}:${dark}`;
  let shown = themeColors.get(id);
  if (!shown) {
    const tone = dark ? PROJECT_TONES.dark : PROJECT_TONES.light;
    let l = tone.l;
    shown = hslHex(hue, tone.s, l);
    while (contrast(shown, tone.ground) < PROJECT_CONTRAST && l > 0.05 && l < 0.95) {
      l += tone.step;
      shown = hslHex(hue, tone.s, l);
    }
    themeColors.set(id, shown);
  }
  return shown;
}

// MARK: Managers and projects

/** FNV-1a 32-bit of the text's UTF-8 bytes. */
export function fnv1a32(text: string): number {
  let h = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) {
    h ^= byte;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/**
 * The board colours a manager may take: teal round to magenta. Amber, lime, rose and orange
 * would read as the states that need the owner, and green and emerald as running, so managers
 * never wear them.
 */
export const MANAGER_COLORS = [4, 5, 6, 7, 8, 9] as const;

/** The manager colour a hash picks, moved on to the next allowed one when it is the project's own colour. */
export function managerIndex(hash: number, project?: number): number {
  const slot = (hash >>> 0) % MANAGER_COLORS.length;
  const i = MANAGER_COLORS[slot];
  return project === i ? MANAGER_COLORS[(slot + 1) % MANAGER_COLORS.length] : i;
}

/**
 * A manager's colour index, from its chat id (the server assigns it once, every device gets the
 * same, and a resume keeps it), apart from its project's colour when that is known.
 */
export function managerColor(chat: string, project?: number): number {
  return managerIndex(fnv1a32(chat), project);
}

/**
 * Each project's colour, by the name the lists give it: every colour the server keeps, a shared
 * project's under its name and sharer as `received` names them.
 */
export function colorsByProject(colors: readonly ProjectColor[] = [], received: readonly ReceivedShare[] = []): Map<string, number> {
  const shown = new Map<string, number>();
  for (const kept of colors) {
    if (!kept.person) {
      shown.set(kept.project, kept.color);
      continue;
    }
    const share = received.find((r) => r.person === kept.person && r.project === kept.project);
    if (share) shown.set(groupTitle({ name: kept.project, sharedBy: share.by }), kept.color);
  }
  return shown;
}

/** The kept colours with a project's set as `canvas_color` keeps it, so everything drawn in it changes before the server answers; `person` for a shared project. */
export function recolored(colors: readonly ProjectColor[], project: string, color: number, person?: string): ProjectColor[] {
  return [...colors.filter((c) => !(c.project === project && c.person === person)), { project, color, ...(person && { person }) }];
}
