// The project page fits a phone from 320 to 430 pixels wide: nothing on it runs past the right edge,
// its muxscope.toml card (Trust or Untrust, Approve) and its shortcuts included.
import { expect, test } from "@playwright/test";
import { open } from "./helpers";

for (const width of [320, 375, 430]) {
  for (const project of ["billing", "muxscope"]) {
    test(`${project}'s page fits ${width} pixels`, async ({ page }) => {
      await page.setViewportSize({ width, height: 844 });
      await open(page, "#/");
      await page.evaluate((p) => (location.hash = `#/project/${p}`), project);
      await expect(page.getByRole("heading", { name: project, exact: true })).toBeVisible();
      await expect(page.getByRole("navigation", { name: "Project shortcuts" })).toBeVisible();
      // What loads after the page: billing's muxscope.toml card, muxscope's agents.
      if (project === "billing") await expect(page.getByRole("button", { name: "Untrust" })).toBeVisible();
      await expect(page.getByRole("region", { name: "Agents" })).toBeVisible();
      const past = await page.evaluate((w) => {
        const out: string[] = [];
        for (const el of Array.from(document.querySelectorAll("main, main *"))) {
          const r = el.getBoundingClientRect();
          if (r.width && r.right > w + 0.5) out.push(`${el.tagName.toLowerCase()}.${String(el.className).split(" ").join(".")} ends at ${Math.round(r.right)}`);
        }
        return out;
      }, width);
      expect(past).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
      await page.screenshot({ path: `test-results/project-page-${project}-${width}.png`, fullPage: true });
    });
  }
}
