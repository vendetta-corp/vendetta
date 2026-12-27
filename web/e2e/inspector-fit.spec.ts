// The chat's inspector fits its column at every desktop width it shows at: a long
// name ellipsized, its buttons and the status panel's within it, nothing past its edge.
import { expect } from "@playwright/test";
import { MOCK, open, test, online } from "./helpers";

for (const width of [1280, 1440, 1600, 1920, 2200]) {
  test(`the inspector fits at ${width} pixels`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1000 });
    await open(page, "#/topic/t1");
    expect((await fetch(`${MOCK}/retitle?topic=t1&title=${encodeURIComponent("Identifying Code Suitable for Plugins across every package")}`)).ok).toBe(true);
    const inspector = page.getByRole("complementary", { name: /^Details of / });
    await expect(inspector).toBeVisible();
    const past = () =>
      inspector.evaluate((aside) => {
        const edge = aside.getBoundingClientRect().right;
        const out: string[] = [];
        for (const el of Array.from(aside.querySelectorAll("*"))) {
          const r = el.getBoundingClientRect();
          // A layer over the whole window, for cards on their way, is no part of the panel.
          if (getComputedStyle(el).position === "fixed") continue;
          if (r.width && r.right > edge + 0.5) out.push(`${el.tagName.toLowerCase()}.${String(el.className).split(" ").join(".")} ends at ${Math.round(r.right)} past ${Math.round(edge)}`);
        }
        return out;
      });
    // The default tab, Changes, holds the diff page in place: its header, views, tree and hunks fit too.
    await expect(inspector.getByRole("tab", { name: /^Changes/ })).toHaveAttribute("aria-selected", "true");
    await expect(inspector.locator(".changes-pane .ui-file").first()).toBeVisible({ timeout: 10_000 });
    expect(await past()).toEqual([]);
    await inspector.getByRole("tab", { name: "Terminal" }).click();
    await expect(inspector.getByRole("tabpanel", { name: "Terminal" })).toBeVisible();
    expect(await past()).toEqual([]);
    await inspector.getByRole("tab", { name: "Usage" }).click();
    await expect(inspector.getByRole("tabpanel", { name: "Usage" })).toBeVisible();
    await expect(inspector.getByRole("meter", { name: "Context used" })).toBeVisible({ timeout: 10_000 });
    expect(await past()).toEqual([]);
    expect(await inspector.evaluate((aside) => aside.scrollWidth <= aside.clientWidth)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/inspector-${width}.png` });
  });
}

test("from 1280 pixels the inspector shows beside a chat, hides and shows again from its header, and stays as left", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t1");
  const inspector = page.getByRole("complementary", { name: /^Details of / });
  const head = page.getByRole("main", { name: "Web client parity" }).locator(".chat__head");
  await expect(inspector).toBeVisible();
  await head.getByRole("button", { name: "Hide details" }).click();
  await expect(inspector).toHaveCount(0);
  // Hidden, the chat's menu still opens the terminal.
  await head.locator(".chat__about").click();
  await expect(page.getByRole("menuitem", { name: "Terminal" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.reload();
  await online(page);
  await expect(head.getByRole("button", { name: "Show details" })).toBeVisible();
  await expect(inspector).toHaveCount(0);
  await head.getByRole("button", { name: "Show details" }).click();
  await expect(inspector).toBeVisible();
  // Narrower, there is no room: no inspector and no toggle.
  await page.setViewportSize({ width: 1200, height: 900 });
  await expect(inspector).toHaveCount(0);
  await expect(head.getByRole("button", { name: /details$/ })).toHaveCount(0);
});
