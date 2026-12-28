// A send Vendetta lost in a restart goes again with its photo; a send pending as the page
// closed goes by itself after a reload. Dropped sends: src/ui/unconfirmed.test.tsx.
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
  await expect(kept.getByRole("img", { name: "Accepted" })).toBeVisible();
  await expect(kept).toHaveCount(1);
  await expect(kept.locator("img")).toHaveCount(1);
  expect(await photos()).toHaveLength(2);
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0]]);
});

test("a send still waiting when the page closed goes by itself after a reload, and shows once", async ({ page }) => {
  await open(page, "#/topic/t4");
  // Vendetta answers in 6 s: the page reloads before then.
  await fetch(`${MOCK}/delay?request=send&ms=6000`);
  await send(page, "Sent as the tab closed");
  await expect(mine(page, "Sent as the tab closed")).toHaveCount(1);
  // Past the page's save of its chats.
  const saved = () =>
    page.evaluate(async () => {
      const open = indexedDB.open("vendetta-state.mock");
      const db: IDBDatabase = await new Promise((resolve) => (open.onsuccess = () => resolve(open.result)));
      const read = db.transaction("kv").objectStore("kv").get("chat:t4");
      return new Promise<string>((resolve) => (read.onsuccess = () => resolve(JSON.stringify(read.result ?? null))));
    });
  await expect.poll(saved).toContain("Sent as the tab closed");
  await fetch(`${MOCK}/delay?request=send&ms=0`);
  await page.reload();
  const sent = mine(page, "Sent as the tab closed");
  await expect(page.locator(".message").filter({ hasText: "Here is my answer to Sent as the tab closed" })).toBeVisible({ timeout: 15_000 });
  await expect(sent).toHaveCount(1);
  await expect(sent.locator(".failed-mark")).toHaveCount(0);
  expect(new Set(await heard()).size).toBe(1);
});
