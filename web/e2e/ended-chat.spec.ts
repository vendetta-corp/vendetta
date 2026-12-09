// An exited chat whose conversation can't continue says why in place of the composer, with Delete.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

test("a chat that can't continue says why before anything is written, and offers Delete", async ({ page }) => {
  await open(page, "#/topic/t8");
  const chat = page.getByRole("main", { name: "Health check" });
  await expect(chat.getByRole("textbox", { name: "Message" })).toBeVisible();
  await fetch(`${MOCK}/ended?topic=t8`);
  const line = chat.getByRole("status").filter({ hasText: "its saved conversation is gone" });
  await expect(line).toBeVisible();
  await expect(chat.getByRole("textbox", { name: "Message" })).toHaveCount(0);
  await page.locator(".chat__bottom").screenshot({ path: `${process.env.E2E_SHOTS ?? "test-results"}/ended-chat.png` });
  await line.getByRole("button", { name: "Delete" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Delete Health check?");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("main", { name: "Health check" })).toHaveCount(0);
});
