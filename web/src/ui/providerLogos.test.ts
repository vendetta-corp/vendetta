// The web's provider marks are the iOS app's, path for path.
import { describe, expect, it } from "vitest";
import { PROVIDER_LOGOS } from "./providerLogos";

const files = import.meta.glob("../../../ios/App/Resources/Assets.xcassets/Providers/provider-*.imageset/provider-*.svg", { eager: true, query: "?raw", import: "default" });
const ios = (name: string) => files[`../../../ios/App/Resources/Assets.xcassets/Providers/provider-${name}.imageset/provider-${name}.svg`] as string;

describe("provider marks", () => {
  it("match the iOS app's assets", () => {
    expect(Object.keys(PROVIDER_LOGOS).sort()).toEqual(["aider", "claude", "codex", "gemini", "omp", "opencode"]);
    for (const [name, logo] of Object.entries(PROVIDER_LOGOS)) {
      const svg = ios(name);
      expect(svg, name).toContain(`viewBox="${logo.viewBox}"`);
      if (logo.transform) expect(svg, name).toContain(`transform="${logo.transform}"`);
      const paths = [...svg.matchAll(/<path d="([^"]+)"/g)].map((m) => m[1]);
      expect(paths, name).toEqual(logo.paths.map((p) => p.d));
    }
  });
});
