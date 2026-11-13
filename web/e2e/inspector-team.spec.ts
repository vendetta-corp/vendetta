// The inspector's Team view: a chat's managers above it to the top and, for a
// manager, its members beneath; the view stays as the owner moves between chats.
import { type Page, expect, test } from "@playwright/test";
import { open } from "./helpers";

test.use({ viewport: { width: 1600, height: 1000 } });

const inspector = (page: Page) => page.getByRole("complementary", { name: /^About / });
const team = (page: Page) => inspector(page).getByRole("region", { name: "Team" });
const names = (page: Page, region: string) => team(page).getByRole("region", { name: region }).locator(".team-view__name");

test("a sub-manager shows its managers above and its members beneath; a member shows the chain above it", async ({ page }) => {
  await open(page, "#/topic/t13");
  await inspector(page).getByRole("button", { name: "Team" }).click();
  await expect(names(page, "Managers")).toHaveText(["Docs lead"]);
  await expect(names(page, "Its team")).toHaveText(["Endpoint examples", "Error codes table"]);
  await expect(team(page).locator(".is-current .team-view__name")).toHaveText("API reference lead");
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/inspector-team-manager.png` });
  // A member opens from there; the view stays Team, now its chain above it, to the top.
  await names(page, "Its team").filter({ hasText: "Endpoint examples" }).click();
  await expect(page).toHaveURL(/#\/topic\/t14$/);
  await expect(names(page, "Managers")).toHaveText(["API reference lead", "Docs lead"]);
  await expect(team(page).getByText("managed by")).toBeVisible();
  await expect(team(page).getByRole("region", { name: "Its team" })).toHaveCount(0);
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/inspector-team-member.png` });
  // An agent in no team says so.
  await page.evaluate(() => (location.hash = "#/topic/t4"));
  await expect(team(page).getByRole("region", { name: "Managers" })).toContainText("In no team.");
});

test("the inspector's view stays as the owner moves between a manager and an agent, and after a reload", async ({ page }) => {
  await open(page, "#/topic/t2");
  await inspector(page).getByRole("button", { name: "Team" }).click();
  await expect(names(page, "Its team")).toHaveText(["Resumed audit", "Web client parity"]);
  await page.evaluate(() => (location.hash = "#/topic/t1"));
  await expect(inspector(page).getByRole("button", { name: "Team" })).toHaveAttribute("aria-pressed", "true");
  await expect(names(page, "Managers")).toHaveText(["Fix the HUD resize"]);
  await page.reload();
  await expect(names(page, "Managers")).toHaveText(["Fix the HUD resize"], { timeout: 15_000 });
  // Terminal too: the chat now shown is read.
  await inspector(page).getByRole("button", { name: "Terminal" }).click();
  await expect(inspector(page).getByRole("heading", { name: "Terminal" })).toBeVisible();
  await page.evaluate(() => (location.hash = "#/topic/t2"));
  await expect(inspector(page).getByRole("button", { name: "Terminal" })).toHaveAttribute("aria-pressed", "true");
  await expect(inspector(page).getByRole("heading", { name: "Terminal" })).toBeVisible();
  await expect(team(page)).toHaveCount(0);
});
