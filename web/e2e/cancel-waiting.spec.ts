// Cancel on a prompt waiting for the agent: it is taken back, marked Cancelled, and never sent.
import { expect } from "@playwright/test";
import { MOCK, open, sentFrames, test } from "./helpers";

test("Cancel on a prompt waiting mid-turn takes it back before the agent has it", async ({ page }) => {
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t4");
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("Start on the copy");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("main", { name: "Checkout copy" }).locator(".working")).toBeVisible();
  await field.fill("Actually, make it longer");
  await page.keyboard.press("Enter");
  const waiting = page.locator(".message--owner", { hasText: "Actually, make it longer" });
  await expect(waiting.locator(".receipt")).toContainText("Waiting");
  // Beside Send now, after it.
  const marks = waiting.locator(".receipt__resend");
  await expect(marks).toHaveText(["Send now", "Cancel"]);
  const cancel = waiting.getByTestId("cancel-waiting");
  await expect(cancel).toHaveAttribute("title", "Takes it back; it is never sent");
  await cancel.click();
  await expect(page.locator(".toast")).toHaveText("Cancelled. It will not be sent.");
  expect(presses.at(-1)).toMatchObject({ data: "n:cancel", topic: "t4" });
  await expect(waiting.locator(".receipt")).toHaveText("Cancelled");
  await expect(waiting.locator(".receipt svg")).toHaveCount(1);
  await expect(waiting.locator(".receipt--dropped")).toHaveCount(0);
  await expect(waiting.locator(".receipt__resend")).toHaveCount(0);
  // The turn ends and nothing waited for it.
  await expect(page.locator(".message--agent", { hasText: "Here is my answer to Start on the copy" })).toBeVisible();
  await expect(page.getByRole("main", { name: "Checkout copy" }).locator(".working")).toHaveCount(0);
  await expect(page.locator(".message--agent", { hasText: "Here is my answer to Actually, make it longer" })).toHaveCount(0);
  // No Resend in its menu.
  await waiting.locator(".bubble").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Resend" })).toHaveCount(0);
});

test("Cancel shows only while Vendetta can keep the prompt, waits for the answer, and a late press says it already went", async ({ page }) => {
  await open(page, "#/topic/t4");
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("A plain prompt");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "A plain prompt" });
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await expect(page.locator(".message--agent", { hasText: "Here is my answer to A plain prompt" })).toBeVisible();
  // The worker reports it waiting, then cancellable: Cancel shows only for the second, with no Send now while the agent is idle.
  await fetch(`${MOCK}/receipt?topic=t4&receipt=waiting`);
  await expect(mine.locator(".receipt")).toContainText("Waiting");
  await expect(mine.getByTestId("cancel-waiting")).toHaveCount(0);
  await fetch(`${MOCK}/receipt?topic=t4&receipt=waiting&cancellable`);
  const cancel = mine.getByTestId("cancel-waiting");
  await expect(cancel).toBeEnabled();
  await expect(mine.getByRole("button", { name: "Send now" })).toHaveCount(0);
  // Pressed, it stays disabled until the answer; the agent took it first.
  await fetch(`${MOCK}/delay?request=press&ms=1500`);
  await cancel.click();
  await expect(cancel).toBeDisabled();
  await fetch(`${MOCK}/receipt?topic=t4&receipt=read`);
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await expect(page.locator(".toast")).toHaveText("It already went to the agent.");
});
