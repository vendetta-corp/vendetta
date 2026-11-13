// The web's provider marks are the iOS app's, path for path and colour for colour.
import { describe, expect, it } from "vitest";
import { PROVIDER_LOGOS } from "./providerLogos";

const files = import.meta.glob("../../../ios/App/Resources/Assets.xcassets/Providers/provider-*.imageset/provider-*.svg", { eager: true, query: "?raw", import: "default" });
const ios = (name: string, dark = false) =>
  files[`../../../ios/App/Resources/Assets.xcassets/Providers/provider-${name}.imageset/provider-${name}${dark ? "-dark" : ""}.svg`] as string | undefined;

describe("provider marks", () => {
  it("match the iOS app's assets, light and dark", () => {
    expect(Object.keys(PROVIDER_LOGOS).sort()).toEqual(["aider", "claude", "codex", "gemini", "omp", "opencode"]);
    for (const [name, logo] of Object.entries(PROVIDER_LOGOS)) {
      const light = ios(name)!;
      expect(light, name).toContain(`viewBox="${logo.viewBox}"`);
      if (logo.transform) expect(light, name).toContain(`transform="${logo.transform}"`);
      const drawn = (svg: string) => [...svg.matchAll(/<path d="([^"]+)" fill="([^"]+)"/g)].map((m) => [m[1], m[2]]);
      const fill = (p: (typeof logo.paths)[number], dark: boolean) => (p.fill === "gradient" ? "url(#g)" : dark ? (p.dark ?? p.fill) : p.fill);
      expect(drawn(light), name).toEqual(logo.paths.map((p) => [p.d, fill(p, false)]));
      // A brand with a dark variant has its own file for it; the others are one file for both.
      const dark = ios(name, true);
      expect(Boolean(dark), name).toBe(logo.paths.some((p) => p.dark));
      if (dark) expect(drawn(dark), name).toEqual(logo.paths.map((p) => [p.d, fill(p, true)]));
      if (logo.gradient) for (const [, color] of logo.gradient.stops) expect(light, name).toContain(`stop-color="${color}"`);
    }
  });
});
