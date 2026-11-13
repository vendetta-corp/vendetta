import { describe, expect, test } from "vitest";
import { ACCENT_CONTRAST, ACCENT_GROUNDS, accentForeground, contextAccent, readableAccent } from "./accent";
import { PROJECT_COLORS } from "./canvas";
import { contrast, luminance } from "./screen";

describe("the context accent", () => {
  test("every board colour reads on every ground in both themes, and its foreground on it", () => {
    for (let i = 0; i < PROJECT_COLORS; i++) {
      const a = contextAccent(i);
      for (const g of ACCENT_GROUNDS.light) expect(contrast(a.light, g)).toBeGreaterThanOrEqual(ACCENT_CONTRAST);
      for (const g of ACCENT_GROUNDS.dark) expect(contrast(a.dark, g)).toBeGreaterThanOrEqual(ACCENT_CONTRAST);
      expect(contrast(a.light, a.onLight)).toBeGreaterThanOrEqual(4.5);
      expect(contrast(a.dark, a.onDark)).toBeGreaterThanOrEqual(4.5);
    }
  });

  test("too light and too dark colours are nudged; readable ones stay", () => {
    const light = readableAccent("#ffee88", false);
    expect(luminance(light)).toBeLessThan(luminance("#ffee88"));
    expect(contrast(light, "#f0f0f2")).toBeGreaterThanOrEqual(ACCENT_CONTRAST);
    const dark = readableAccent("#201060", true);
    expect(luminance(dark)).toBeGreaterThan(luminance("#201060"));
    expect(contrast(dark, "#242426")).toBeGreaterThanOrEqual(ACCENT_CONTRAST);
    expect(readableAccent("#1f5fbf", false)).toBe("#1f5fbf");
  });

  test("the foreground is the better of white and black", () => {
    expect(accentForeground("#103080")).toBe("#ffffff");
    expect(accentForeground("#a0e090")).toBe("#000000");
  });
});
