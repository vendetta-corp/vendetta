// The web client against the mock endpoint: a member whose manager runs in another project.
// Changelog sweep runs in acme-art.shop; its manager, Docs lead, in docs-site.
import { type Page, expect } from "@playwright/test";
import { open, projectGroup, titled, test } from "./helpers";

const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

/** The row titled `title` in a project page's Agents list. */
const pageRow = (page: Page, project: string, title: string) =>
  page
    .getByRole("main", { name: project })
    .getByRole("region", { name: "Agents" })
    .locator(".row")
    .filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });

async function shot(page: Page, name: string) {
  await page.screenshot({ path: test.info().outputPath(`${name}.png`) });
}

test("lists a member in its own project managed by its manager elsewhere, and in its manager's with its own project", async ({ page }) => {
  await open(page);
  // In its own project it heads a row of its own.
  const own = titled(projectGroup(page, "acme-art.shop"), "Changelog sweep");
  await expect(own).toHaveCount(1);
  await expect(own).not.toHaveClass(/row--member/);
  const mark = own.getByTestId("managed-by");
  await expect(mark).toHaveText("Managed by Docs lead");
  await expect(mark).toHaveAccessibleName("Managed by Docs lead");
  await expect(own.locator(".team-tag--member:not(.managed-by)")).toHaveCount(0);
  // Beneath its manager it stays nested, with its own project's name.
  const nested = titled(projectGroup(page, "docs-site"), "Changelog sweep");
  await expect(nested).toHaveClass(/row--member/);
  await expect(nested.getByTestId("elsewhere-project")).toHaveText("acme-art.shop");
  await expect(nested.getByRole("img", { name: "In acme-art.shop" })).toBeVisible();
  // A member sharing its manager's project wears neither.
  const same = titled(projectGroup(page, "docs-site"), "API reference lead");
  await expect(same.locator(".managed-by, .elsewhere-tag")).toHaveCount(0);
  await own.scrollIntoViewIfNeeded();
  await shot(page, "list-desktop");
  // "Managed by" opens the manager's chat; the nested row opens the member's.
  await mark.click();
  await expect(page).toHaveURL(/#\/topic\/t11$/);
  await expect(page.getByRole("main", { name: "Docs lead" })).toBeVisible();
  await nested.locator(".row__title").click();
  await expect(page).toHaveURL(/#\/topic\/t12$/);
});

test("marks the member the same way on each project's page", async ({ page }) => {
  await open(page, "#/project/acme-art.shop");
  const own = pageRow(page, "acme-art.shop", "Changelog sweep");
  await expect(own.getByTestId("managed-by")).toHaveText("Managed by Docs lead");
  await shot(page, "project-own-desktop");
  await open(page, "#/project/docs-site");
  const nested = pageRow(page, "docs-site", "Changelog sweep");
  await expect(nested).toHaveClass(/row--member/);
  await expect(nested.getByTestId("elsewhere-project")).toHaveText("acme-art.shop");
  await shot(page, "project-manager-desktop");
  await open(page, "#/project/acme-art.shop");
  await pageRow(page, "acme-art.shop", "Changelog sweep").getByTestId("managed-by").click();
  await expect(page).toHaveURL(/#\/topic\/t11$/);
});

test.describe("on a phone", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 });

  test("shows both marks in the list and on the project pages, and a tap on Managed by opens the manager", async ({ page }) => {
    await open(page);
    const own = page.getByRole("region", { name: "acme-art.shop", exact: true }).locator(".row").filter({ has: page.locator(".row__title", { hasText: /^Changelog sweep$/ }) });
    await own.scrollIntoViewIfNeeded();
    await expect(own.getByTestId("managed-by")).toBeVisible();
    // The name keeps the first line whole.
    const title = own.locator(".row__title");
    expect(await title.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    await shot(page, "list-phone");
    // A phone's project page hides the link dot: go there as a link does.
    await page.goto("/#/project/docs-site");
    const nested = pageRow(page, "docs-site", "Changelog sweep");
    await expect(nested.getByTestId("elsewhere-project")).toBeVisible();
    await shot(page, "project-manager-phone");
    await page.goto("/#/project/acme-art.shop");
    const mark = pageRow(page, "acme-art.shop", "Changelog sweep").getByTestId("managed-by");
    await expect(mark).toBeVisible();
    // The mark stays whole; the words after it clip.
    await expect(mark).toHaveText("Managed by Docs lead");
    expect(await mark.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    await shot(page, "project-own-phone");
    await mark.tap();
    await expect(page).toHaveURL(/#\/topic\/t11$/);
    // No sideways scroll.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  });
});
