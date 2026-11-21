// An agent whose status went unreported (its native bridge stopped) says for how
// long, quietly, on its row and in its chat's header.
import { expect } from "@playwright/test";
import { open, row, test } from "./helpers";

test("a stale status says for how long on the row and in the header", async ({ page }) => {
  await open(page, "#/topic/t15");
  await expect(row(page, "Error codes table").locator(".stale-for")).toHaveText("Status stale for 3h");
  const header = page.getByRole("main", { name: "Error codes table" }).locator(".chat__stale");
  await expect(header).toHaveText("Status stale for 3h");
  // Only the stale one says so.
  await expect(row(page, "Endpoint examples").locator(".stale-for")).toHaveCount(0);
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/stale-status.png` });
});
