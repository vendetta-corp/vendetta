// A member whose manager runs in another project, on a phone: its name and Managed by mark stay
// whole, and nothing scrolls sideways. Where the marks show: src/ui/cross-project.test.tsx.
// Changelog sweep runs in acme-art.shop; its manager, Docs lead, in docs-site.
import { type Page, expect } from "@playwright/test";
import { open, test } from "./helpers";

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
