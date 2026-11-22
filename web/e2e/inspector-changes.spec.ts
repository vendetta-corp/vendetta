// The inspector's Changes: the changes the chat's agent opened and, for a
// manager, its team's, each with its state and line counts, opening the change
// on a click; no section for a chat with none.
import { type Page, expect } from "@playwright/test";
import { open, test } from "./helpers";

test.use({ viewport: { width: 1600, height: 1000 } });

const inspector = (page: Page) => page.getByRole("complementary", { name: /^About / });
const changes = (page: Page) => inspector(page).getByRole("region", { name: "Changes" });
const titles = (page: Page) => changes(page).locator(".inspector__change-title");
const rowOf = (page: Page, title: string) => changes(page).getByRole("button").filter({ hasText: title });

test("an agent's changes show beside its chat, each with its state and counts, and open on a click", async ({ page }) => {
  await open(page, "#/topic/t1");
  // Its own, not one it no longer shows (the mock's hidden change).
  await expect(titles(page)).toHaveText(["Reconnect the app link with backoff"]);
  const row = rowOf(page, "Reconnect the app link with backoff");
  await expect(row).toContainText("Open");
  await expect(row.locator(".num")).toHaveText(/^\+\d+ −\d+$/);
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/inspector-changes.png` });
  await row.click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-/);
  await expect(page.getByRole("main", { name: "Reconnect the app link with backoff" })).toBeVisible();
});

test("a manager's inspector lists its own changes and its team's, and follows the chat shown", async ({ page }) => {
  await open(page, "#/topic/t2");
  await expect(titles(page)).toHaveText(["Keep the HUD card on screen after a resize", "Reconnect the app link with backoff"]);
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/inspector-changes-manager.png` });
  // A lead with none of its own: its members', at their states.
  await page.evaluate(() => (location.hash = "#/topic/t16"));
  await expect(titles(page)).toHaveText(["Invoice totals in minor units", "Ledger test fixtures from one builder"]);
  await expect(rowOf(page, "Invoice totals in minor units")).toContainText("Closed");
  await page.evaluate(() => (location.hash = "#/topic/t4"));
  await expect(titles(page)).toHaveText(["Shorter shipping note at checkout"]);
  await expect(rowOf(page, "Shorter shipping note at checkout")).toContainText("Merged");
  // No changes, no section.
  await page.evaluate(() => (location.hash = "#/topic/t6"));
  await expect(inspector(page).getByRole("heading", { name: /^Resumed audit/ })).toBeVisible();
  await expect(changes(page)).toHaveCount(0);
});
