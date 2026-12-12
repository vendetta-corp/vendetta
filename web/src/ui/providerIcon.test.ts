// A harness's icon and name come from the harness list alone: its logo as an image
// from a blob URL, and an id no harness has as itself with the generic agent icon.
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { setKnownHarnesses } from "../kit/harnesses";
import type * as Wire from "../kit/wire";

const fake = vi.hoisted(() => ({
  harnesses: [] as Wire.Harness[],
  urls: new Map<string, string>(),
}));

vi.mock("../model/store", () => ({
  store: {
    get harnesses() {
      return fake.harnesses;
    },
    isOnline: false,
    subscribe: () => () => {},
    blobs: { url: (id: string) => fake.urls.get(id) },
    blobUrl: async (id: string) => fake.urls.get(id),
  },
  useApp: <T,>(select: (s: { harnesses: Wire.Harness[]; fetchRounds: Map<string, number> }) => T): T => select({ harnesses: fake.harnesses, fetchRounds: new Map() }),
}));

const { ProviderIcon, providerName } = await import("./common");

const harness = (id: string, name: string, logo?: Wire.HarnessLogo): Wire.Harness => ({ id, name, ...(logo ? { logo } : {}), capabilities: [], efforts: [], launchable: true, running: true });
const icon = (provider: string) => renderToStaticMarkup(createElement(ProviderIcon, { provider }));

beforeEach(() => {
  fake.harnesses = [
    harness("lumen", "Lumen", { svg: "logo-svg-aa-lumen", png: "logo-png-aa-lumen", svg_dark: "logo-svg-bb-lumen", png_dark: "logo-png-bb-lumen" }),
    harness("plain", "Plain Agent"),
  ];
  fake.urls = new Map([
    ["logo-svg-aa-lumen", "blob:light"],
    ["logo-svg-bb-lumen", "blob:dark"],
  ]);
  setKnownHarnesses(fake.harnesses);
});

describe("ProviderIcon", () => {
  it("draws an id no harness has as its id with the generic agent icon", () => {
    const html = icon("gone-agent");
    expect(providerName("gone-agent")).toBe("gone-agent");
    expect(html).toContain('aria-label="gone-agent"');
    expect(html).toContain("provider-icon__generic");
    expect(html).not.toContain("<img");
    expect(html).not.toContain("data-provider");
  });

  it("draws a harness's logo as images from blob URLs, its dark variant beside the light one, named as declared", () => {
    const html = icon("lumen");
    expect(html).toContain('aria-label="Lumen"');
    expect(html).toContain('data-provider="lumen"');
    expect(html).toMatch(/<img src="blob:light"[^>]*class="provider-icon__logo is-light"/);
    expect(html).toMatch(/<img src="blob:dark"[^>]*class="provider-icon__logo is-dark"/);
    expect(html).not.toContain("<svg");
  });

  it("draws a harness without a logo, or one still loading, as the generic icon under its declared name", () => {
    expect(icon("plain")).toContain('aria-label="Plain Agent"');
    expect(icon("plain")).toContain("provider-icon__generic");
    fake.urls.clear();
    expect(icon("lumen")).toContain("provider-icon__generic");
    expect(icon("lumen")).toContain('aria-label="Lumen"');
  });
});
