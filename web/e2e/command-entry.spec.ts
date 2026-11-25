// Command mode's entry takes nothing away: the sidebar's nav and a phone's dock
// are as they were before command mode, Overview first, and Command is a headset
// in the chat list's corner, with its own jump letter.
import { type Page, expect } from "@playwright/test";
import { open, test } from "./helpers";

const labels = (page: Page, selector: string) => page.locator(selector).evaluateAll((els) => els.map((el) => el.getAttribute("aria-label") || el.textContent!.trim()));

test("the sidebar's nav is as before command mode, and Command is in its top row", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, "#/");
  const nav = page.locator(".sidebar__nav .nav-item");
  await expect(nav.first()).toHaveAccessibleName(/^Overview/);
  // Apps, the apps plugin's screen, sits after Overview by its order.
  expect(await labels(page, ".sidebar__nav .nav-item")).toEqual(["Overview", "Apps", "Changes", "Issues", "Tasks", "Calendar", "Schedules"]);
  await expect(page.locator(".sidebar__nav").getByRole("button", { name: "Command" })).toHaveCount(0);
  const actions = page.locator(".sidebar__actions");
  await expect(actions.getByRole("button", { name: "Command" })).toBeVisible();
  for (const name of ["Talk to Master", "New agent", "Select agents", "More"]) await expect(actions.getByRole("button", { name, exact: true })).toBeVisible();
  // K, as before.
  await page.keyboard.press("Alt+g");
  await expect(actions.locator('[data-jump-key="command"] .key-hint--jump')).toHaveText("K");
});

test("a phone's dock is as before command mode, and Command is in the chat list's corner", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "#/");
  // At 390 px six fit beside New agent: Changes and Issues, the plugins' screens past them, are in the ⋯ menu.
  expect(await labels(page, ".dock__item")).toEqual(["Chats", "Overview", "Apps", "Tasks", "Schedules", "Settings"]);
  await expect(page.locator(".dock__action")).toHaveAccessibleName("New agent");
  const head = page.locator(".sidebar__head");
  await expect(head.getByRole("button", { name: "Command" })).toBeVisible();
  for (const name of ["Talk to Master", "More"]) await expect(head.getByRole("button", { name, exact: true })).toBeVisible();
  // The corner fits on the phone: no button of it leaves the screen.
  for (const box of await head.locator("button").evaluateAll((els) => els.map((el) => el.getBoundingClientRect().right))) expect(box).toBeLessThanOrEqual(390);
});
