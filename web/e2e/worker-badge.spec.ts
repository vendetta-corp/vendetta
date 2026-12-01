// Chats on a coordinator's workers: while they run on more than one, a project's header names
// the workers its chats run on, and a chat's row names its own only where its project spans
// workers, as on iOS; on one worker alone, none does. Two
// projects of one name, one on each worker, fold apart (docs/app-protocol.md, "Workers").
import { expect } from "@playwright/test";
import { MOCK, online, open, projectGroup, row, test } from "./helpers";

test("a chat on another worker, and its project, name the worker while chats run on more than one", async ({ page }) => {
  await open(page);
  // All on the server's own worker: no chat names one.
  await expect(page.locator(".sidebar .worker-mark")).toHaveCount(0);
  await fetch(`${MOCK}/on-workers`);
  await page.reload();
  await online(page);
  // vm's project runs on vm alone: its header says so, its rows do not.
  await expect(row(page, "Checkout copy").first()).toBeVisible();
  await expect(row(page, "Checkout copy").first().locator(".worker-mark")).toHaveCount(0);
  await expect(row(page, "Release notes").first().locator(".worker-mark")).toHaveCount(0);
  // Two acme-art.shop projects: vm's says so, this worker's does not.
  const shops = projectGroup(page, "acme-art.shop");
  await expect(shops).toHaveCount(2);
  const onVm = shops.filter({ has: page.locator(".project").getByRole("img", { name: "On vm" }) });
  const here = shops.filter({ hasNot: page.locator(".project .worker-mark") });
  await expect(onVm).toHaveCount(1);
  await expect(here).toHaveCount(1);
  await expect(projectGroup(page, "vendetta").locator(".project .worker-mark")).toHaveCount(0);
  await onVm.screenshot({ path: `test-results/worker-badge-${test.info().project.name}.png` });
  // Folding one leaves the other open, after a reload too.
  await here.getByRole("button", { name: "Hide acme-art.shop's agents" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  await expect(row(page, "Checkout copy").first()).toBeVisible();
  await page.reload();
  await online(page);
  await expect(row(page, "Product photos")).toHaveCount(0);
  await expect(row(page, "Checkout copy").first()).toBeVisible();
});
