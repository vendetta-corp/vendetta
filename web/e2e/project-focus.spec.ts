import { expect } from "@playwright/test";
import { open, test } from "./helpers";

test("the project tree follows the open chat and its chevron folds the focused project", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t4", { followProjects: "true" });
  const shop = page.locator('.sidebar section.group[aria-label="acme-art.shop"]');
  await expect(shop.locator(".row").first()).toBeVisible();
  await expect(page.locator('.sidebar section.group[aria-label="vendetta"] .row')).toHaveCount(0);
  const fold = shop.locator(".project__fold");
  const box = (await fold.boundingBox())!;
  expect(box.width).toBeGreaterThanOrEqual(24);
  expect(box.height).toBeGreaterThanOrEqual(24);
  await fold.hover();
  await expect(fold).toHaveAttribute("title", /^Hide /);
  await fold.click();
  await expect(shop.locator(".row")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("Alt+ArrowDown walks the visible rows of the focused project, past a stale manual fold", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t4", { followProjects: "true", "mock.collapsedProjects": JSON.stringify(["g-shop"]) });
  const rows = page.locator(".sidebar .row__link");
  await expect(rows.nth(1)).toBeVisible();
  const hrefs = await rows.evaluateAll((els) => els.map((el) => el.getAttribute("href")));
  const next = hrefs[hrefs.indexOf("#/topic/t4") + 1];
  await page.keyboard.press("Alt+ArrowDown");
  await expect(page).toHaveURL(new RegExp(`${next!.replace("#", "#")}$`));
});
