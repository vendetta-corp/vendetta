// How a project's rows and header fit at each width, which needs a browser's layout: a row's
// folder and branch, and a phone's project header. What places offer and start: src/ui/places.test.tsx.
import { expect } from "@playwright/test";
import { MOCK, open, test, online } from "./helpers";

test.use({ viewport: { width: 390, height: 844 } });

type Page = import("@playwright/test").Page;

/** vendetta's page with two of its chats in its worktree, on its branch, the rest in its own folder on main. */
async function checkouts(page: Page) {
  await open(page, "#/");
  // After open, which resets the mock: the reload's snapshot has them.
  await fetch(`${MOCK}/checkouts`);
  await page.reload();
  await online(page);
  await page.evaluate(() => (location.hash = "#/project/vendetta"));
  const places = page.getByRole("region", { name: "Agents", exact: true }).locator(".row__where", { hasText: "places · places" });
  await expect(places.first()).toBeVisible();
  return { places };
}

test("at phone width a worktree row's folder fits whole", async ({ page }) => {
  const { places } = await checkouts(page);
  // At phone width the worktree's folder fits whole.
  const head = places.locator(".row__where-head").first();
  expect(await head.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("a narrow row cuts its folder from its start, never its branch", async ({ page }) => {
  await page.setViewportSize({ width: 300, height: 700 });
  const { places } = await checkouts(page);
  const where = places.first();
  // The folder's head is cut; its last folder, the dot, and the branch are whole and inside the row.
  const head = where.locator(".row__where-head");
  expect(await head.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
  const box = (await where.boundingBox())!;
  const branch = (await where.locator(".row__where-branch").boundingBox())!;
  expect(branch.x + branch.width).toBeLessThanOrEqual(box.x + box.width + 0.5);
});

test("a wide window shows each row's folder and branch whole", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const { places } = await checkouts(page);
  const head = places.locator(".row__where-head").first();
  expect(await head.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("a project's name stays in its header on a phone, its actions in one menu", async ({ page }) => {
  await open(page, "#/");
  await page.evaluate(() => (location.hash = "#/project/vendetta"));
  const title = page.getByRole("heading", { level: 1, name: "vendetta" });
  await expect(title).toBeVisible();
  // The whole name shows, not an ellipsis.
  await expect.poll(() => title.evaluate((el) => el.scrollWidth <= el.clientWidth && el.clientWidth > 40)).toBe(true);
  const head = page.locator(".screen__head");
  await expect(head.getByRole("button", { name: "Pin project" })).toBeVisible();
  await expect(head.getByRole("button", { name: "Project actions" })).toBeVisible();
});
