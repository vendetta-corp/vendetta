// Code shows every character as typed. That is set once, with its font (`code`, `pre`, `.mono` in base.css): a rule
// that names the font again, or sets it with the `font` shorthand, would draw "--" and "=>" joined.
import { readdirSync, readFileSync } from "node:fs";
import { expect, test } from "vitest";

test("one rule sets the code font, and never joins two characters", () => {
  const rules = readdirSync("src/styles")
    .filter((file) => file.endsWith(".css") && file !== "tokens.css")
    .flatMap((file) => [...readFileSync(`src/styles/${file}`, "utf8").matchAll(/([^{}]+)\{([^{}]*var\(--font-mono\)[^{}]*)\}/g)])
    .map(([, selector, body]) => ({ selector: selector.replace(/\/\*.*?\*\//gs, "").trim(), body }))
    // What is typed there shows as dots.
    .filter(({ selector }) => selector !== ".secret-card__ask-input:not(:placeholder-shown)");
  expect(rules.map(({ selector }) => selector)).toEqual(["code,\npre,\nkbd,\n.mono"]);
  expect(rules[0].body).toContain("font-variant-ligatures: none;");
});
