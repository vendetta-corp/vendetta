// The chat list's corner on a phone fits beside Command: no button of it leaves the screen.
// What the nav, dock, and corner hold: src/ui/command-entry.test.tsx.
import { expect } from "@playwright/test";
import { open, test } from "./helpers";

test("a phone's chat list corner fits on the screen", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "#/");
  const head = page.locator(".sidebar__head");
  await expect(head.getByRole("button", { name: "Command" })).toBeVisible();
  for (const box of await head.locator("button").evaluateAll((els) => els.map((el) => el.getBoundingClientRect().right))) expect(box).toBeLessThanOrEqual(390);
});
