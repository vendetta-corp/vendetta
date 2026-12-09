// Where each chat runs (#381): on a coordinator's fleet every chat names its worker, its own
// endpoint's too, and a sandbox's chat its sandbox; a row puts the place before its folder or
// beside its name, the header and details in full, and search finds a chat by it. A project's
// header names the workers its chats run on. Two projects of one name, one on each worker, fold
// apart (docs/app-protocol.md, "Workers").
import { expect } from "@playwright/test";
import { MOCK, online, open, projectGroup, row, test } from "./helpers";

test("every chat names where it runs, and its project the workers its chats run on", async ({ page }) => {
  await open(page);
  // Off a coordinator: a host's own chat names no place.
  await expect(page.locator(".sidebar .worker-mark")).toHaveCount(0);
  await expect(row(page, "Product photos").first().locator(".place-mark")).toHaveCount(0);
  // A sandbox's chat names its sandbox.
  await expect(row(page, "Pantry sync").first().getByRole("img", { name: "On sandbox groceries" })).toBeVisible();
  await page.locator(".sidebar").screenshot({ path: `test-results/places-before-${test.info().project.name}.png` });
  await fetch(`${MOCK}/on-workers`);
  await page.reload();
  await online(page);
  // Every row names its worker: vm's chat vm, the rest desk.
  await expect(row(page, "Checkout copy").first().getByRole("img", { name: "On vm" })).toBeVisible();
  await expect(row(page, "Product photos").first().getByRole("img", { name: "On desk" })).toBeVisible();
  await expect(row(page, "Pantry sync").first().getByRole("img", { name: "On desk · sandbox groceries" })).toBeVisible();
  // Search finds a chat by where it runs.
  await page.keyboard.press("Control+k");
  await page.keyboard.type("vm");
  await expect(page.getByRole("dialog").getByText("Checkout copy")).toBeVisible();
  await page.keyboard.press("Escape");
  // Two acme-art.shop projects: one on vm, one on desk.
  const shops = projectGroup(page, "acme-art.shop");
  await expect(shops).toHaveCount(2);
  const onVm = shops.filter({ has: page.locator(".project").getByRole("img", { name: "On vm" }) });
  const here = shops.filter({ has: page.locator(".project").getByRole("img", { name: "On desk" }) });
  await expect(onVm).toHaveCount(1);
  await expect(here).toHaveCount(1);
  await page.locator(".sidebar").screenshot({ path: `test-results/places-after-${test.info().project.name}.png` });
  await onVm.screenshot({ path: `test-results/worker-badge-${test.info().project.name}.png` });
  // Folding one leaves the other open, after a reload too.
  await here.getByRole("button", { name: "Hide acme-art.shop's agents" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  await expect(row(page, "Checkout copy").first()).toBeVisible();
  await page.reload();
  await online(page);
  await expect(row(page, "Product photos")).toHaveCount(0);
  await expect(row(page, "Checkout copy").first()).toBeVisible();
  // The header says it in full.
  await row(page, "Checkout copy").first().click();
  await expect(page.locator(".chat__head .chat__place")).toHaveText("vm");
  await page.locator(".chat__head").screenshot({ path: `test-results/places-header-${test.info().project.name}.png` });
});
