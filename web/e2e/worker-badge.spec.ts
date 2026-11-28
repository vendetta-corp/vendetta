// Chats on a coordinator's workers: while they run on more than one, each chat on another
// worker and its project's row name that worker quietly; on one alone, none does
// (docs/app-protocol.md, "Workers").
import { expect } from "@playwright/test";
import { MOCK, online, open, projectGroup, row, test } from "./helpers";

test("a chat on another worker, and its project, name the worker while chats run on more than one", async ({ page }) => {
  await open(page);
  // All on the server's own worker: no chat names one.
  await expect(page.locator(".sidebar .worker-mark")).toHaveCount(0);
  await fetch(`${MOCK}/on-workers`);
  await page.reload();
  await online(page);
  const checkout = row(page, "Checkout copy").first();
  await expect(checkout.getByRole("img", { name: "On vm" })).toBeVisible();
  await expect(row(page, "Release notes").first().locator(".worker-mark")).toHaveCount(0);
  await expect(projectGroup(page, "acme-art.shop").locator(".project").getByRole("img", { name: "On vm" })).toBeVisible();
  await expect(projectGroup(page, "vendetta").locator(".project .worker-mark")).toHaveCount(0);
  await projectGroup(page, "acme-art.shop").screenshot({ path: `test-results/worker-badge-${test.info().project.name}.png` });
});
