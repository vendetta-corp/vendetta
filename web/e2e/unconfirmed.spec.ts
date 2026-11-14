// Sends a dropped connection never confirmed: they fail at once, as on iOS,
// and Muxscope's copy, when it had one after all, takes the failure away.
import { expect, test } from "@playwright/test";
import { MOCK, open } from "./helpers";

const mine = (page: import("@playwright/test").Page, text: string) => page.locator(".message--owner").filter({ hasText: text });

async function send(page: import("@playwright/test").Page, text: string) {
  await page.getByLabel("Message", { exact: true }).fill(text);
  await page.keyboard.press("Enter");
}

test("a send its connection dropped unread fails at once, Not confirmed", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/drop?request=send`);
  await send(page, "Lost on the way");
  await expect(mine(page, "Lost on the way").locator(".failed-mark")).toContainText("Not confirmed", { timeout: 3_000 });
  // The next connection has no copy: it stays failed, to send again or discard.
  await page.waitForTimeout(1_500);
  await expect(mine(page, "Lost on the way").locator(".failed-mark")).toContainText("Not confirmed");
  await expect(mine(page, "Lost on the way")).toHaveCount(1);
});

test("a send Muxscope took before the connection dropped clears its failure once the copy arrives", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/drop?request=send&taken`);
  await send(page, "Made it after all");
  const sent = mine(page, "Made it after all");
  await expect(sent.locator(".receipt")).toHaveText("Read", { timeout: 15_000 });
  await expect(sent.locator(".failed-mark")).toHaveCount(0);
  await expect(sent).toHaveCount(1);
});

test("a send still waiting when the page closed reads Not confirmed after a reload", async ({ page }) => {
  await open(page, "#/topic/t4");
  // Muxscope answers in 6 s: the page reloads before then.
  await fetch(`${MOCK}/delay?request=send&ms=6000`);
  await send(page, "Sent as the tab closed");
  await expect(mine(page, "Sent as the tab closed")).toHaveCount(1);
  // Past the page's save of its chats.
  await page.waitForTimeout(1_500);
  await fetch(`${MOCK}/delay?request=send&ms=0`);
  await page.reload();
  await expect(mine(page, "Sent as the tab closed").locator(".failed-mark")).toContainText("Not confirmed", { timeout: 3_000 });
});
