// Sends a dropped connection never confirmed: each goes again once on the next
// connection under its own ID, which Vendetta runs once; unanswered again, it
// fails, as on iOS, and Vendetta's copy, when it had one after all, takes the
// failure away. A send Vendetta lost in a restart goes again with its photo.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

/** A 1x1 PNG. */
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

const mine = (page: import("@playwright/test").Page, text: string) => page.locator(".message--owner").filter({ hasText: text });

async function send(page: import("@playwright/test").Page, text: string) {
  await page.getByLabel("Message", { exact: true }).fill(text);
  await page.keyboard.press("Enter");
}

/** The client IDs of the sends the mock heard, in order. */
const heard = async (): Promise<string[]> => (await (await fetch(`${MOCK}/link`)).json()).heard;

test("a send its connection dropped unread goes again once, and dropped again fails, Not confirmed", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/drop?request=send&times=2`);
  await send(page, "Lost on the way");
  await expect(mine(page, "Lost on the way").locator(".failed-mark")).toContainText("Not confirmed", { timeout: 15_000 });
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0]]);
  // The next connection has no copy: it stays failed, to send again or discard.
  await page.waitForTimeout(1_500);
  await expect(mine(page, "Lost on the way").locator(".failed-mark")).toContainText("Not confirmed");
  await expect(mine(page, "Lost on the way")).toHaveCount(1);
});

test("a send Vendetta took before the connection dropped clears its failure once the copy arrives", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/drop?request=send&taken`);
  await send(page, "Made it after all");
  const sent = mine(page, "Made it after all");
  await expect(sent.locator(".receipt")).toHaveText("Read", { timeout: 15_000 });
  await expect(sent.locator(".failed-mark")).toHaveCount(0);
  await expect(sent).toHaveCount(1);
  // It went again under its own ID, and Vendetta ran it once.
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0]]);
});

test("a send Vendetta lost in a restart goes again with its photo, under its own ID, and shows once", async ({ page }) => {
  await open(page, "#/topic/t4");
  // Vendetta takes it, and restarts before the agent gets it.
  await fetch(`${MOCK}/lost?hold`);
  await page.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "dot.png", mimeType: "image/png", buffer: Buffer.from(PNG, "base64") });
  await send(page, "Keep this");
  const photos = async (): Promise<unknown[]> => (await fetch(`${MOCK}/photos`)).json();
  await expect.poll(async () => (await photos()).length).toBe(1);
  const kept = mine(page, "Keep this");
  await expect(kept.locator(".failed-mark")).toHaveCount(0);
  await fetch(`${MOCK}/lost`);
  // The agent got it this time, and answers.
  await expect(page.locator(".message").filter({ hasText: "Here is my answer to Keep this" })).toBeVisible({ timeout: 15_000 });
  await expect(kept.getByRole("img", { name: "Delivered" })).toBeVisible();
  await expect(kept).toHaveCount(1);
  await expect(kept.locator("img")).toHaveCount(1);
  expect(await photos()).toHaveLength(2);
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0]]);
});

test("a send still waiting when the page closed reads Not confirmed after a reload", async ({ page }) => {
  await open(page, "#/topic/t4");
  // Vendetta answers in 6 s: the page reloads before then.
  await fetch(`${MOCK}/delay?request=send&ms=6000`);
  await send(page, "Sent as the tab closed");
  await expect(mine(page, "Sent as the tab closed")).toHaveCount(1);
  // Past the page's save of its chats.
  await page.waitForTimeout(1_500);
  await fetch(`${MOCK}/delay?request=send&ms=0`);
  await page.reload();
  await expect(mine(page, "Sent as the tab closed").locator(".failed-mark")).toContainText("Not confirmed", { timeout: 3_000 });
});
