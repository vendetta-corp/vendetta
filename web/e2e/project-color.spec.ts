// A project's Color from the chat list's project menu and the project page, at phone width:
// any project, one with no live agent too, and everything in its colour follows at once.
import { type Page, expect, test } from "@playwright/test";
import { agentsSent, open } from "./helpers";

test.use({ viewport: { width: 390, height: 844 } });

const context = (page: Page) => page.evaluate(() => document.documentElement.dataset.context ?? null);
const barColor = (page: Page, project: string) =>
  page.locator(".project", { has: page.locator(".project__name", { hasText: new RegExp(`^${project}$`) }) }).locator(".q-pbar").evaluate((el) => getComputedStyle(el).backgroundColor);

test("a project with no live agent takes a colour from its menu, and its page's accent follows", async ({ page }) => {
  const picks = agentsSent(page, "canvas_color");
  await open(page, "#/");
  // billing's agents are all off the board: no frame, so no colour yet.
  const grey = await barColor(page, "billing");
  await page.getByRole("button", { name: "Actions for billing", exact: true }).click();
  await page.getByRole("menuitem", { name: "Color" }).click();
  const swatches = page.getByRole("menuitemradio");
  await expect(swatches).toHaveCount(12);
  await expect(page.locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(0);
  await page.screenshot({ path: "test-results/project-color-list-menu.png" });
  await swatches.filter({ hasText: "Teal" }).click();
  await expect.poll(() => picks.length).toBe(1);
  expect(picks[0]).toEqual({ project: "billing", color: 4 });
  await expect.poll(() => barColor(page, "billing")).not.toBe(grey);
  await page.screenshot({ path: "test-results/project-color-list.png" });

  // Its page wears it, and its Color button shows it checked; picking another changes the accent at once.
  await page.evaluate(() => (location.hash = "#/project/billing"));
  await expect.poll(() => context(page)).not.toBeNull();
  const teal = await context(page);
  await page.getByRole("button", { name: "Color" }).click();
  await expect(page.getByRole("menuitemradio", { name: "Teal" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("menuitemradio", { name: "Teal" })).toBeInViewport();
  await page.screenshot({ path: "test-results/project-color-page-menu.png" });
  await page.getByRole("menuitemradio", { name: "Rose" }).click();
  await expect.poll(() => picks.length).toBe(2);
  expect(picks[1]).toEqual({ project: "billing", color: 10 });
  await expect.poll(() => context(page)).not.toBe(teal);
  await page.screenshot({ path: "test-results/project-color-page.png" });

  // Kept by the server: after a reload it is still Rose.
  await page.reload();
  await expect.poll(() => context(page)).not.toBeNull();
  await page.getByRole("button", { name: "Color" }).click();
  await expect(page.getByRole("menuitemradio", { name: "Rose" })).toHaveAttribute("aria-checked", "true");
});

test("a team's manager colour moves off its project's new colour", async ({ page }) => {
  await open(page, "#/");
  // t2 manages Fix the HUD resize in muxscope: its rail and tag colour differs from muxscope's whichever it takes.
  for (const name of ["Teal", "Sky", "Blue", "Indigo", "Violet", "Magenta"]) {
    await page.getByRole("button", { name: "Actions for muxscope", exact: true }).click();
    await page.getByRole("menuitem", { name: "Color" }).click();
    await page.getByRole("menuitemradio", { name }).click();
    await page.evaluate(() => (location.hash = "#/project/muxscope"));
    await expect.poll(() => context(page)).not.toBeNull();
    const project = await context(page);
    await page.evaluate(() => (location.hash = "#/topic/t1"));
    await expect.poll(() => context(page)).not.toBeNull();
    expect(await context(page)).not.toBe(project);
    await page.evaluate(() => (location.hash = "#/"));
    await expect.poll(() => context(page)).toBeNull();
  }
});
