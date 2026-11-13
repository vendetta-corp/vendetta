// The app's accent taken from the project or team on screen: a board colour made to
// read on the app's pages, and what to draw on it. iOS repeats this in MuxscopeKit's
// ContextAccent.swift; a later move to crates/kit can serve both.
import { projectColor } from "./canvas";
import { contrast, mix } from "./screen";

/** What tinted text and icons need against the page they sit on (WCAG non-text). */
export const ACCENT_CONTRAST = 3;

/** The grounds an accent sits on in each theme: the page and the inset surface (composer, cards). */
export const ACCENT_GROUNDS = {
  light: ["#fbfbfc", "#f0f0f2"],
  dark: ["#171719", "#242426"],
} as const;

/** `color` darkened (light) or lightened (dark) in small steps until it reads on every ground of that theme. */
export function readableAccent(color: string, dark: boolean): string {
  const grounds = dark ? ACCENT_GROUNDS.dark : ACCENT_GROUNDS.light;
  const toward = dark ? "#ffffff" : "#000000";
  let shown = color;
  for (let step = 1; step <= 25 && grounds.some((g) => contrast(shown, g) < ACCENT_CONTRAST); step++) {
    shown = mix(color, toward, step * 0.04);
  }
  return shown;
}

/** White or black, whichever reads better on `color`: the glyph on a filled accent button. */
export function accentForeground(color: string): "#ffffff" | "#000000" {
  return contrast(color, "#ffffff") >= contrast(color, "#000000") ? "#ffffff" : "#000000";
}

/** Board colour `index` as the accent in each theme, with what reads on it. */
export function contextAccent(index: number): { light: string; dark: string; onLight: string; onDark: string } {
  const light = readableAccent(projectColor(index, false), false);
  const dark = readableAccent(projectColor(index, true), true);
  return { light, dark, onLight: accentForeground(light), onDark: accentForeground(dark) };
}
