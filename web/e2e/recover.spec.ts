// A part of the page that fails to draw shows a note in its place, the rest of the page
// stays, and it draws again on Try again or once new chat state arrives.
import { expect } from "@playwright/test";
import { open, row, test } from "./helpers";

const fail = (page: import("@playwright/test").Page, part: string | null) =>
  page.evaluate((part) => {
    (window as unknown as { VENDETTA_TEST: Record<string, unknown> }).VENDETTA_TEST = { RENDER_ERROR: part };
  }, part);

test("an open chat that fails to draw leaves the chat list, and draws again on Try again", async ({ page }) => {
  await open(page);
  await fail(page, "screen");
  await row(page, "Release notes").first().click();
  const note = page.getByRole("alert").filter({ hasText: "This part didn't load" });
  await expect(note).toBeVisible();
  await expect(row(page, "Release notes").first()).toBeVisible();
  await fail(page, null);
  await note.getByRole("button", { name: "Try again" }).click();
  await expect(page.locator(".chat__head")).toContainText("Release notes");
  await expect(note).toHaveCount(0);
});
