// The chat's inspector fits its column at every desktop width it shows at: a long
// name ellipsized, its buttons and the status panel's within it, nothing past its edge.
import { expect, test } from "@playwright/test";
import { MOCK, open } from "./helpers";

for (const width of [1500, 1600, 1920, 2200]) {
  test(`the inspector fits at ${width} pixels`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1000 });
    await open(page, "#/topic/t1");
    expect((await fetch(`${MOCK}/retitle?topic=t1&title=${encodeURIComponent("Identifying Code Suitable for Plugins across every package")}`)).ok).toBe(true);
    const inspector = page.getByRole("complementary", { name: /^About / });
    await expect(inspector).toBeVisible();
    await inspector.getByRole("button", { name: "Status" }).click();
    await expect(inspector.getByRole("heading", { name: "Status" })).toBeVisible();
    await expect(inspector.getByRole("heading", { name: "Usage & Context" })).toBeVisible();
    await expect(inspector.getByRole("meter", { name: "Context used" })).toBeVisible({ timeout: 10_000 });
    const past = await inspector.evaluate((aside) => {
      const edge = aside.getBoundingClientRect().right;
      const out: string[] = [];
      for (const el of Array.from(aside.querySelectorAll("*"))) {
        const r = el.getBoundingClientRect();
        if (r.width && r.right > edge + 0.5) out.push(`${el.tagName.toLowerCase()}.${String(el.className).split(" ").join(".")} ends at ${Math.round(r.right)} past ${Math.round(edge)}`);
      }
      return out;
    });
    expect(past).toEqual([]);
    expect(await inspector.evaluate((aside) => aside.scrollWidth <= aside.clientWidth)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/inspector-${width}.png` });
  });
}
