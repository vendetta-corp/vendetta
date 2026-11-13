// Deleting asks once where Delete was chosen, then runs the agents delete action:
// no chat opens and nothing is sent into one. Refusals show there; several go in one go.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, row, selectionBar } from "./helpers";

/** With `COMPOSER_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) {
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${dir}/${name}.png` });
  }
}

const MESSAGE = "This deletes the chat and its history in Muxscope, with its Telegram topics and Discord channels. Files on disk stay.";
const SEVERAL = "This deletes the chats and their history in Muxscope, with their Telegram topics and Discord channels. Files on disk stay.";
const deletes = async () => (await fetch(`${MOCK}/deletes`)).json() as Promise<Record<string, unknown>[]>;

/** Every chat message the page sends: none may be "/delete". */
function sentTexts(page: Page): string[] {
  const texts: string[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "send") texts.push(frame.text);
      } catch {}
    }),
  );
  return texts;
}

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1280, height: 900 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`a row's menu asks right there and deletes; no chat opens (${size.name})`, async ({ page }) => {
      const texts = sentTexts(page);
      await open(page);
      await row(page, "Checkout copy").click({ button: "right" });
      await page.getByRole("menuitem", { name: "Delete agent and chat" }).click();
      const dialog = page.getByRole("dialog", { name: "Delete Checkout copy?" });
      await expect(dialog).toContainText(MESSAGE);
      await shot(page, `delete-list-${size.name}`);
      await dialog.getByRole("button", { name: "Delete" }).click();
      // A live agent stops first: its row says so meanwhile.
      await expect(row(page, "Checkout copy").getByRole("status", { name: "Deleting" })).toBeVisible();
      await expect(row(page, "Checkout copy")).toHaveCount(0);
      await expect(page.locator(".toast")).toHaveText("Deleted Checkout copy");
      await expect(page).toHaveURL(/#\/$/);
      expect(await deletes()).toEqual([{ topic: "t4" }]);
      expect(texts).not.toContain("/delete");
    });

    test(`a chat's menu asks over the chat and deletes it (${size.name})`, async ({ page }) => {
      const texts = sentTexts(page);
      await open(page);
      await row(page, "Product photos").locator(".row__title").click();
      await page.getByRole("main", { name: "Product photos" }).getByRole("button", { name: "More", exact: true }).click();
      await page.getByRole("menuitem", { name: "Delete agent and chat" }).click();
      const dialog = page.getByRole("dialog", { name: "Delete Product photos?" });
      await expect(dialog).toContainText(MESSAGE);
      await shot(page, `delete-chat-${size.name}`);
      await dialog.getByRole("button", { name: "Delete" }).click();
      await expect(page.locator(".toast")).toHaveText("Deleted Product photos");
      await expect(page.getByRole("main", { name: "Product photos" })).toHaveCount(0);
      expect(await deletes()).toEqual([{ topic: "t5" }]);
      expect(texts).not.toContain("/delete");
    });
  });
}

test("a refusal shows where Delete was chosen and changes nothing", async ({ page }) => {
  await open(page);
  await row(page, "Pantry sync").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(row(page, "Pantry sync").locator(".kept-mark, [aria-label='Kept']").first()).toBeVisible();
  await row(page, "Pantry sync").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete agent and chat" }).click();
  await page.getByRole("dialog", { name: "Delete Pantry sync?" }).getByRole("button", { name: "Delete" }).click();
  await expect(page.locator(".toast--error")).toHaveText("It is kept; stop keeping it first. Nothing was deleted.");
  await expect(row(page, "Pantry sync")).toBeVisible();
  expect(await deletes()).toEqual([]);
});

test("several chosen chats go with one confirmation; one refused is said with how many went", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Checkout copy" }).click();
  await page.getByRole("checkbox", { name: "Select Release notes" }).click();
  await selectionBar(page).getByRole("button", { name: "Delete" }).click();
  const dialog = page.getByRole("dialog", { name: "Delete 2 Chats?" });
  await expect(dialog).toContainText(SEVERAL);
  await shot(page, "delete-several");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(selectionBar(page)).toHaveCount(0);
  await expect(page.locator(".toast--error")).toHaveText("Deleted 1 of 2; It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted.", { timeout: 10_000 });
  await expect(row(page, "Checkout copy")).toHaveCount(0);
  await expect(row(page, "Release notes")).toBeVisible();
});
