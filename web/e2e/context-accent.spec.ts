// Settings > Match project colors: the accent follows the chat's team or project, at phone width.
import { type Page, expect, test } from "@playwright/test";
import { contrast } from "../src/kit/colors";
import { open } from "./helpers";

test.use({ viewport: { width: 390, height: 844 } });

const context = (page: Page) => page.evaluate(() => document.documentElement.dataset.context ?? null);
const accent = (page: Page) => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--color-accent").trim());
const go = async (page: Page, hash: string) => {
  await page.evaluate((h) => {
    location.hash = h;
  }, hash);
};
/** `rgb(r, g, b)` or `color(srgb r g b)` as `#rrggbb`. */
const hex = (css: string) => {
  const n = css.match(/[\d.]+/g)!.slice(0, 3).map(Number);
  const bytes = css.startsWith("color(") ? n.map((v) => Math.round(v * 255)) : n;
  return "#" + bytes.map((v) => v.toString(16).padStart(2, "0")).join("");
};

for (const mode of ["light", "dark"] as const) {
  test(`a chat takes its team's colour, else its project's, in ${mode} mode, and Send stays readable`, async ({ page }) => {
    await open(page, "#/", { appearance: JSON.stringify(mode) });
    const normal = await accent(page);
    expect(await context(page)).toBeNull();

    // In Fix the HUD resize's team: the manager's colour, the same for every member.
    await go(page, "#/topic/t1");
    await expect.poll(() => context(page)).not.toBeNull();
    const team = await context(page);
    await go(page, "#/topic/t6");
    await expect.poll(() => context(page)).toBe(team);
    await go(page, "#/topic/t2");
    await expect.poll(() => context(page)).toBe(team);

    // In no team: its project's, the project page's own.
    await go(page, "#/project/muxscope");
    await expect.poll(() => context(page)).not.toBeNull();
    const project = await context(page);
    expect(project).not.toBe(team);
    await go(page, "#/topic/t3");
    await expect.poll(() => context(page)).toBe(project);

    // The filled Send button: its glyph reads on the accent, which reads on the page.
    await page.getByLabel("Message", { exact: true }).fill("Hello");
    const send = page.locator(".send-button").first();
    await expect.poll(async () => hex(await send.evaluate((el) => getComputedStyle(el).backgroundColor))).toBe(
      await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue(document.documentElement.dataset.mode === "light" ? "--ctx-light" : "--ctx-dark").trim()),
    );
    const [bg, fg] = await send.evaluate((el) => [getComputedStyle(el).backgroundColor, getComputedStyle(el).color]);
    expect(contrast(hex(bg), hex(fg))).toBeGreaterThanOrEqual(4.5);
    await page.screenshot({ path: `test-results/context-accent-${mode}.png` });

    // Back home: the normal accent.
    await go(page, "#/");
    await expect.poll(() => context(page)).toBeNull();
    await expect.poll(() => accent(page)).toBe(normal);
  });
}

test("with Match project colors off, chats keep the app's accent", async ({ page }) => {
  await open(page, "#/");
  await go(page, "#/settings");
  const toggle = page.getByRole("switch", { name: "Match project colors" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await go(page, "#/");
  const normal = await accent(page);
  await go(page, "#/topic/t1");
  await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
  expect(await context(page)).toBeNull();
  expect(await accent(page)).toBe(normal);
  await page.screenshot({ path: "test-results/context-accent-off.png" });
  // Kept for this browser.
  await page.reload();
  await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
  expect(await context(page)).toBeNull();
  await go(page, "#/settings");
  await expect(page.getByRole("switch", { name: "Match project colors" })).toHaveAttribute("aria-checked", "false");
});
