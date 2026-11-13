// The chat's inspector fits its column at every desktop width it shows at: a long
// name ellipsized, its buttons and the status panel's within it, nothing past its edge.
import { expect, test } from "@playwright/test";
import { MOCK, open } from "./helpers";

for (const width of [1280, 1440, 1600, 1920, 2200]) {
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

test("from 1280 pixels the inspector shows beside a chat, hides and shows again from its header, and stays as left", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t1");
  const inspector = page.getByRole("complementary", { name: /^About / });
  const head = page.getByRole("main", { name: "Web client parity" }).locator(".chat__head");
  await expect(inspector).toBeVisible();
  await head.getByRole("button", { name: "Hide details" }).click();
  await expect(inspector).toHaveCount(0);
  // Hidden, the header offers Status and Terminal itself again.
  await expect(head.getByRole("button", { name: "Check status" })).toBeVisible();
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
  await expect(head.getByRole("button", { name: "Show details" })).toBeVisible();
  await expect(inspector).toHaveCount(0);
  await head.getByRole("button", { name: "Show details" }).click();
  await expect(inspector).toBeVisible();
  // Narrower, there is no room: no inspector and no toggle.
  await page.setViewportSize({ width: 1200, height: 900 });
  await expect(inspector).toHaveCount(0);
  await expect(head.getByRole("button", { name: /details$/ })).toHaveCount(0);
});
