// A chat's window: it holds rows as drawn, so a long run of folded in-between
// responses never hides a short chat's older messages behind Show earlier.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open } from "./helpers";

/** The Checkout copy chat with 60 in-between responses after its few messages. */
async function withSteps(page: Page, prefs: Record<string, string>) {
  await open(page, "#/topic/t4", prefs);
  expect((await fetch(`${MOCK}/steps?topic=t4&n=60`)).ok).toBe(true);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
  return page.getByRole("main", { name: "Checkout copy" });
}

test("folded, 60 in-between responses are one row: the whole short chat shows, no Show earlier", async ({ page }) => {
  const chat = await withSteps(page, { foldResponses: "true" });
  await expect(chat.locator(".folded")).toHaveCount(1);
  await expect(chat.getByText("Make the checkout copy shorter and friendlier.")).toBeAttached();
  await expect(chat.getByRole("button", { name: "Show earlier messages" })).toHaveCount(0);
});

test("unfolded, the newest 60 rows show, and Show earlier brings the older ones that exist", async ({ page }) => {
  const chat = await withSteps(page, { foldResponses: "false" });
  const earlier = chat.getByRole("button", { name: "Show earlier messages" });
  await expect(earlier).toBeVisible();
  await expect(chat.getByText("Make the checkout copy shorter and friendlier.")).toHaveCount(0);
  await earlier.click();
  await expect(chat.getByText("Make the checkout copy shorter and friendlier.")).toBeAttached();
  await expect(earlier).toHaveCount(0);
});
