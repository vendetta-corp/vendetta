// The composer's photos: draft attachments kept on the device, @Photo N references, and editing a photo before it goes.
import { type Page, expect, test } from "@playwright/test";
import { open, row, sentFrames } from "./helpers";

const library = (page: Page) => page.locator("input[type=file][accept='image/*,video/*']:not([capture])");
const files = (page: Page) => page.locator("input[type=file]:not([accept])");
const tray = (page: Page) => page.getByLabel("Attachments").locator(".tray__item");

/** A PNG `w` by `h`, a dark left half and a light right one. */
async function png(page: Page, w: number, h: number): Promise<Buffer> {
  const data = await page.evaluate(
    ([w, h]) => {
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d")!;
      ctx.fillStyle = "#335";
      ctx.fillRect(0, 0, w, h);
      ctx.fillStyle = "#cdb";
      ctx.fillRect(w / 2, 0, w / 2, h);
      return canvas.toDataURL("image/png").split(",")[1];
    },
    [w, h],
  );
  return Buffer.from(data, "base64");
}

/** The tray's pictures' sizes, in order. */
const traySizes = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLImageElement>(".tray__item img")].map((img) => (img.complete && img.naturalWidth ? `${img.naturalWidth}x${img.naturalHeight}` : "loading")),
  );

test("a draft's attachments stay on the device until the message is sent", async ({ page }) => {
  await open(page, "#/topic/t5");
  await library(page).setInputFiles({ name: "a.png", mimeType: "image/png", buffer: await png(page, 40, 30) });
  await expect(tray(page)).toHaveCount(1);
  // Leaving the chat keeps it: the list says the draft has an attachment.
  await row(page, "Fix the HUD resize").click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  await expect(tray(page)).toHaveCount(0);
  const t5 = row(page, "Product photos");
  await expect(t5.locator(".row__subtitle")).toHaveText("Draft: 1 attachment");
  await t5.click();
  await expect(tray(page)).toHaveCount(1);
  // So does a reload, with the text typed beside it.
  await page.getByLabel("Message", { exact: true }).fill("Here it is");
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await expect(tray(page)).toHaveCount(1);
  await expect.poll(() => traySizes(page)).toEqual(["40x30"]);
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("Here it is");
  // Sent, the draft is gone, after a reload too.
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.locator(".message--owner .images .tile")).toHaveCount(1);
  await expect(tray(page)).toHaveCount(0);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(".message--owner .images .tile").last()).toBeVisible();
  await expect(tray(page)).toHaveCount(0);
  await expect(page.locator(".sidebar .row__draft")).toHaveCount(0);
});

test("removing a draft's last attachment forgets it", async ({ page }) => {
  await open(page, "#/topic/t5");
  await library(page).setInputFiles({ name: "a.png", mimeType: "image/png", buffer: await png(page, 40, 30) });
  await expect(tray(page)).toHaveCount(1);
  await page.getByRole("button", { name: "Remove a.png" }).click();
  await expect(tray(page)).toHaveCount(0);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole("main").getByLabel("Message", { exact: true })).toBeVisible();
  await page.waitForTimeout(300);
  await expect(tray(page)).toHaveCount(0);
  await expect(page.locator(".sidebar .row__draft")).toHaveCount(0);
});

test("@ lists the message's own photos first, as chips that send their references", async ({ page }) => {
  const frames = sentFrames(page, ["send"]);
  await open(page, "#/topic/t5");
  const field = page.getByLabel("Message", { exact: true });
  await files(page).setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") });
  await library(page).setInputFiles({ name: "a.png", mimeType: "image/png", buffer: await png(page, 40, 30) });
  await library(page).setInputFiles({ name: "b.png", mimeType: "image/png", buffer: await png(page, 30, 40) });
  await expect(tray(page)).toHaveCount(3);
  // A photo is named by its place among all the attachments: the file is the first.
  await field.pressSequentially("Circle @");
  const options = page.getByRole("listbox", { name: "Mention" }).getByRole("option");
  await expect(options.nth(0)).toHaveText("Photo 2");
  await expect(options.nth(1)).toHaveText("Photo 3");
  await expect(options.nth(0).locator("img.mention__thumb")).toBeVisible();
  await expect(options.nth(2)).not.toHaveText(/^Photo/);
  await options.nth(1).click();
  const chips = field.locator(".photo-ref");
  await expect(chips).toHaveText(["@Photo 3"]);
  await field.pressSequentially("and @pho");
  await field.press("Enter");
  await expect(chips).toHaveText(["@Photo 3", "@Photo 2"]);
  // Backspace takes a chip whole.
  await field.press("Backspace");
  await field.press("Backspace");
  await expect(chips).toHaveText(["@Photo 3"]);
  await expect(field).toHaveText("Circle @Photo 3 and ");
  await field.pressSequentially("not the rest");
  // Removing the file moves the photos down, and their names with them.
  await page.getByRole("button", { name: "Remove notes.txt" }).click();
  await expect(tray(page)).toHaveCount(2);
  await expect(field).toHaveText("Circle @Photo 2 and not the rest");
  await expect(chips).toHaveText(["@Photo 2"]);
  await field.press("Enter");
  await expect.poll(() => frames.length).toBe(1);
  expect(frames[0]).toMatchObject({ text: "Circle @Photo 2 and not the rest", mentions: [{ kind: "photo", id: "2" }] });
  // The sent message shows the name as a chip, which opens that photo.
  const sent = page.locator(".message--owner").last();
  const chip = sent.getByRole("button", { name: "@Photo 2" });
  await expect(chip).toBeVisible();
  await expect(sent).not.toContainText("Muxscope references");
  await chip.click();
  const viewer = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(viewer).toBeVisible();
  const shown = viewer.locator(".viewer__page:not([aria-hidden=true]) img");
  await expect.poll(() => shown.evaluate((img: HTMLImageElement) => `${img.naturalWidth}x${img.naturalHeight}`)).toBe("30x40");
});
