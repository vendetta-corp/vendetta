// What drawing Markdown costs: each update of a reply that grows (fixtures/markdown), and 60
// replies at once. Prints both. Run on its own: `bunx playwright test e2e/markdown-perf.spec.ts --project=chrome`.
import { readFileSync } from "node:fs";
import { expect } from "@playwright/test";
import { open, test } from "./helpers";

/** An update fits in a frame many times over, on a busy host too. */
const UPDATE_MAX = 8;

test("a growing reply takes little of a frame", async ({ page }) => {
  test.setTimeout(120_000);
  await open(page);
  for (const name of ["rich", "plain"]) {
    const reply = readFileSync(new URL(`../../fixtures/markdown/${name}.md`, import.meta.url), "utf8");
    const cost = await page.evaluate(
      async ([module, reply]) => ((await import(module)) as { measure(reply: string): { update: number; open60: number } }).measure(reply),
      ["/src/ui/markdownCost.tsx", reply],
    );
    console.log("markdown-perf", name, JSON.stringify(cost));
    expect(cost.update).toBeLessThan(UPDATE_MAX);
  }
});
