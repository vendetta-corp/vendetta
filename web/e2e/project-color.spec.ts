// A project's Color from the chat list's project menu and the project page, at phone width:
// any project, one with no live agent too, and everything in its colour follows at once.
import { type Page, expect } from "@playwright/test";
import { agentsSent, open, test } from "./helpers";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

test.use({ viewport: { width: 390, height: 844 } });

/** A project bar with no colour yet. */
const GREY = "rgb(58, 58, 60)";

/** A project page's Color: on a phone, in its Project actions menu. */
async function pageColor(page: Page) {
  await page.getByRole("button", { name: "Project actions" }).click();
  await page.getByRole("menuitem", { name: "Color" }).click();
}

const context = (page: Page) => page.evaluate(() => document.documentElement.dataset.context ?? null);
const barColor = (page: Page, project: string) =>
  page.locator(".project", { has: page.locator(".project__name", { hasText: new RegExp(`^${project}$`) }) }).locator(".q-pbar").evaluate((el) => getComputedStyle(el).backgroundColor);

test("a project takes another colour from its menu, and its page's accent follows", async ({ page }) => {
  const picks = agentsSent(page, "canvas_color");
  await open(page, "#/");
  // billing has the colour the overview gave it; another replaces it at once.
  await expect.poll(() => barColor(page, "billing")).not.toBe(GREY);
  const grey = await barColor(page, "billing");
  await page.getByRole("button", { name: "Actions for billing", exact: true }).click();
  await page.getByRole("menuitem", { name: "Color" }).click();
  const swatches = page.getByRole("menuitemradio");
  await expect(swatches).toHaveCount(12);
  await expect(page.locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(1);
  await expect(page.getByRole("menuitemradio", { name: "Teal" })).toHaveAttribute("aria-checked", "false");
  await page.screenshot({ path: "test-results/project-color-list-menu.png" });
  await swatches.filter({ hasText: "Teal" }).click();
  await expect.poll(() => picks.length).toBe(1);
  expect(picks[0]).toEqual({ project: "billing", color: 4 });
  await expect.poll(() => barColor(page, "billing")).not.toBe(grey);
  await page.screenshot({ path: "test-results/project-color-list.png" });

  // Its page wears it, and its Color (in Project actions on a phone) shows it checked; picking another changes the accent at once.
  await page.evaluate(() => (location.hash = "#/project/billing"));
  await expect.poll(() => context(page)).not.toBeNull();
  const teal = await context(page);
  await pageColor(page);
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
  await pageColor(page);
  await expect(page.getByRole("menuitemradio", { name: "Rose" })).toHaveAttribute("aria-checked", "true");
});

test("a team's manager colour moves off its project's new colour", async ({ page }) => {
  await open(page, "#/");
  // t2 manages Fix the HUD resize in vendetta: its rail and tag colour differs from vendetta's whichever it takes.
  for (const name of ["Teal", "Sky", "Blue", "Indigo", "Violet", "Magenta"]) {
    await page.getByRole("button", { name: "Actions for vendetta", exact: true }).click();
    await page.getByRole("menuitem", { name: "Color" }).click();
    await page.getByRole("menuitemradio", { name }).click();
    await page.evaluate(() => (location.hash = "#/project/vendetta"));
    await expect.poll(() => context(page)).not.toBeNull();
    const project = await context(page);
    // The chat takes its team's colour once it shows, never its project's.
    await page.evaluate(() => (location.hash = "#/topic/t1"));
    await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
    await expect.poll(() => context(page)).not.toBe(project);
    expect(await context(page)).not.toBeNull();
    await page.evaluate(() => (location.hash = "#/"));
    await expect.poll(() => context(page)).toBeNull();
  }
});

test.describe("shared", () => {
  test.afterAll(async () => {
    await fetch(`${MOCK}/sharing?off`);
  });

  test("a project another person shares takes a colour named with their person, its own same-named one untouched", async ({ page }) => {
    await fetch(`${MOCK}/reset`);
    await fetch(`${MOCK}/sharing?on`);
    const picks = agentsSent(page, "canvas_color");
    await page.goto("/");
    await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
    await page.reload();
    await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
    const title = "recipes · Ana";
    const grey = await barColor(page, title);
    await page.getByRole("button", { name: `Actions for ${title}`, exact: true }).click();
    await page.getByRole("menuitem", { name: "Color" }).click();
    await page.getByRole("menuitemradio", { name: "Violet" }).click();
    await expect.poll(() => picks.length).toBe(1);
    expect(picks[0]).toEqual({ project: "recipes", color: 8, person: "ana" });
    await expect.poll(() => barColor(page, title)).not.toBe(grey);
    await page.screenshot({ path: "test-results/project-color-shared-list.png" });

    // Its page offers it too, the new one checked.
    await page.evaluate((t) => (location.hash = `#/project/${encodeURIComponent(t)}`), title);
    await expect.poll(() => context(page)).not.toBeNull();
    await page.getByRole("button", { name: "Color" }).click();
    await expect(page.getByRole("menuitemradio", { name: "Violet" })).toHaveAttribute("aria-checked", "true");
    await page.screenshot({ path: "test-results/project-color-shared-page.png" });
  });
});
