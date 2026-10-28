// Reads fixtures/speakable.json, which the server's own narration derived, so
// the web reads a reply aloud as the server's voice would; the iOS kit runs the same.
import { describe, expect, it } from "vitest";
import { speakable } from "./speakable";

const files = import.meta.glob<{ text: string; spoken: string }[]>("../../../fixtures/speakable.json", { eager: true, import: "default" });
const cases = Object.values(files)[0] ?? [];

describe("speakable", () => {
  it("has the server's cases", () => expect(cases.length).toBeGreaterThan(0));
  for (const { text, spoken } of cases) {
    it(`reads ${JSON.stringify(text.slice(0, 40))} as the server does`, () => expect(speakable(text)).toBe(spoken));
  }
});
