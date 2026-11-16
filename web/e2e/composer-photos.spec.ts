// The composer's photos: draft attachments kept on the device, @Photo N references, and editing a photo before it goes.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, row, sentFrames } from "./helpers";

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
  // The removal is written to this device's storage before the page goes.
  await expect.poll(() => page.evaluate(() => new Promise<number>((resolve) => {
    const open = indexedDB.open("vendetta-drafts");
    open.onsuccess = () => {
      const count = open.result.transaction("attachments").objectStore("attachments").count();
      count.onsuccess = () => (open.result.close(), resolve(count.result));
    };
  }))).toBe(0);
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
  await expect(sent).not.toContainText("Vendetta references");
  await chip.click();
  const viewer = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(viewer).toBeVisible();
  const shown = viewer.locator(".viewer__page:not([aria-hidden=true]) img");
  await expect.poll(() => shown.evaluate((img: HTMLImageElement) => `${img.naturalWidth}x${img.naturalHeight}`)).toBe("30x40");
});

/** Drags on the editor's photo between two places given as shares of its width and height. */
/** Opens a photo in the editor and waits for it to be drawn there: until then a drag lands on an empty canvas and draws nothing. */
async function editPhoto(page: Page, name: string) {
  await page.getByRole("button", { name: `Edit ${name}` }).click();
  // Turn is off until the photo has loaded.
  await expect(page.getByRole("dialog", { name: "Edit photo" }).getByRole("button", { name: "Turn" })).toBeEnabled();
}

async function drag(page: Page, from: [number, number], to: [number, number], steps = 8) {
  const box = (await page.getByRole("img", { name: /^Photo\./ }).boundingBox())!;
  const at = ([x, y]: [number, number]) => [box.x + x * box.width, box.y + y * box.height] as const;
  await page.mouse.move(...at(from));
  await page.mouse.down();
  for (let i = 1; i <= steps; i++) await page.mouse.move(...at([from[0] + ((to[0] - from[0]) * i) / steps, from[1] + ((to[1] - from[1]) * i) / steps]));
  await page.mouse.up();
}

/** Whether the tray's first photo has the red the editor draws with somewhere in it. */
const trayHasRed = (page: Page) =>
  page.evaluate(() => {
    const img = document.querySelector<HTMLImageElement>(".tray__item img")!;
    const c = document.createElement("canvas");
    [c.width, c.height] = [img.naturalWidth, img.naturalHeight];
    const ctx = c.getContext("2d")!;
    ctx.drawImage(img, 0, 0);
    const data = ctx.getImageData(0, 0, c.width, c.height).data;
    for (let i = 0; i < data.length; i += 4) if (data[i] > 200 && data[i + 1] < 90 && data[i + 2] < 90) return true;
    return false;
  });

test("an attached photo is drawn on, turned, and cropped before it goes, in its place", async ({ page }) => {
  await open(page, "#/topic/t5");
  await library(page).setInputFiles({ name: "a.png", mimeType: "image/png", buffer: await png(page, 400, 300) });
  await library(page).setInputFiles({ name: "b.png", mimeType: "image/png", buffer: await png(page, 40, 30) });
  await expect.poll(() => traySizes(page)).toEqual(["400x300", "40x30"]);
  const editor = page.getByRole("dialog", { name: "Edit photo" });
  const photo = editor.getByRole("img", { name: /^Photo\./ });
  // Escape leaves it as it was.
  await page.getByRole("button", { name: "Edit a.png" }).click();
  await expect(editor).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
  await expect.poll(() => traySizes(page)).toEqual(["400x300", "40x30"]);

  await editPhoto(page, "a.png");
  await expect(editor.getByRole("radio", { name: "Pen" })).toHaveAttribute("aria-checked", "true");
  await expect(editor.getByRole("radio", { name: "Red" })).toHaveAttribute("aria-checked", "true");
  await editor.getByRole("radio", { name: "Rectangle" }).click();
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await expect(photo).toHaveAttribute("data-shapes", "1");
  // A tap makes no rectangle.
  await drag(page, [0.1, 0.1], [0.1, 0.1], 1);
  await expect(photo).toHaveAttribute("data-shapes", "1");
  await editor.getByRole("radio", { name: "Pen" }).click();
  await editor.getByRole("radio", { name: "Blue" }).click();
  await drag(page, [0.2, 0.8], [0.8, 0.7]);
  await expect(photo).toHaveAttribute("data-shapes", "2");
  await page.keyboard.press("Control+z");
  await expect(photo).toHaveAttribute("data-shapes", "1");
  await editor.getByRole("button", { name: "Redo" }).click();
  await expect(photo).toHaveAttribute("data-shapes", "2");
  await editor.getByRole("button", { name: "Undo" }).click();
  await expect(photo).toHaveAttribute("data-shapes", "1");
  // A quarter turn stands it up; a crop keeps the middle half of its width.
  const before = (await photo.boundingBox())!;
  await editor.getByRole("button", { name: "Turn" }).click();
  await expect.poll(async () => { const b = (await photo.boundingBox())!; return b.height > b.width; }).toBe(true);
  expect(before.width).toBeGreaterThan(before.height);
  await editor.getByRole("radio", { name: "Crop" }).click();
  await expect(editor.getByText("Drag across the part to keep")).toBeVisible();
  await drag(page, [0.25, 0], [0.75, 1]);
  await expect(editor.getByText("Keep this part?")).toBeVisible();
  await editor.getByRole("button", { name: "Crop", exact: true }).click();
  await expect(photo).toHaveAttribute("data-shapes", "1");
  await editor.getByRole("button", { name: "Done" }).click();
  await expect(editor).toHaveCount(0);
  // The photo is replaced where it was, turned and cropped, its rectangle drawn in.
  await expect.poll(() => traySizes(page)).toEqual([expect.stringMatching(/^1(4[5-9]|5[0-5])x(39\d|400)$/), "40x30"]);
  expect(await trayHasRed(page)).toBe(true);
  await expect(page.getByRole("button", { name: "Edit a.jpg" })).toBeVisible();
  // The draft keeps the edited photo.
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await expect.poll(() => traySizes(page)).toEqual([expect.stringMatching(/^1(4[5-9]|5[0-5])x(39\d|400)$/), "40x30"]);
});

test("the photo editor draws every tool", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await open(page, "#/topic/t5");
  const picture = await page.evaluate(() => {
    const c = document.createElement("canvas");
    [c.width, c.height] = [1600, 1000];
    const ctx = c.getContext("2d")!;
    const sky = ctx.createLinearGradient(0, 0, 0, 1000);
    sky.addColorStop(0, "#9fb8cf");
    sky.addColorStop(1, "#e8e0d0");
    ctx.fillStyle = sky;
    ctx.fillRect(0, 0, 1600, 1000);
    ctx.fillStyle = "#4a5b52";
    ctx.beginPath();
    ctx.moveTo(0, 760);
    ctx.quadraticCurveTo(500, 520, 900, 700);
    ctx.quadraticCurveTo(1250, 820, 1600, 640);
    ctx.lineTo(1600, 1000);
    ctx.lineTo(0, 1000);
    ctx.fill();
    ctx.fillStyle = "#2d3a44";
    ctx.fillRect(980, 380, 260, 340);
    ctx.fillStyle = "#f4d27a";
    ctx.fillRect(1030, 440, 60, 80);
    ctx.fillRect(1130, 440, 60, 80);
    return c.toDataURL("image/png").split(",")[1];
  });
  await library(page).setInputFiles({ name: "house.png", mimeType: "image/png", buffer: Buffer.from(picture, "base64") });
  await editPhoto(page, "house.png");
  const editor = page.getByRole("dialog", { name: "Edit photo" });
  const photo = editor.getByRole("img", { name: /^Photo\./ });
  await editor.getByRole("radio", { name: "Rectangle" }).click();
  await drag(page, [0.6, 0.36], [0.79, 0.74]);
  await editor.getByRole("radio", { name: "Arrow" }).click();
  await editor.getByRole("radio", { name: "Yellow" }).click();
  await editor.getByRole("radio", { name: "Thick" }).click();
  await drag(page, [0.3, 0.3], [0.57, 0.48]);
  await editor.getByRole("radio", { name: "Ellipse" }).click();
  await editor.getByRole("radio", { name: "Green" }).click();
  await editor.getByRole("radio", { name: "Medium" }).click();
  await drag(page, [0.08, 0.62], [0.36, 0.86]);
  await editor.getByRole("radio", { name: "Pen" }).click();
  await editor.getByRole("radio", { name: "White" }).click();
  await drag(page, [0.42, 0.88], [0.9, 0.84], 14);
  await editor.getByRole("radio", { name: "Text" }).click();
  await drag(page, [0.12, 0.12], [0.12, 0.12], 1);
  await editor.getByLabel("Text on the photo").fill("This window");
  await editor.getByRole("button", { name: "Add" }).click();
  await expect(photo).toHaveAttribute("data-shapes", "5");
  await editor.getByRole("radio", { name: "Red" }).click();
  await editor.getByRole("radio", { name: "Rectangle" }).click();
  const shots = process.env.PHOTO_EDITOR_SHOT;
  if (shots) await page.screenshot({ path: shots });
  await editor.getByRole("button", { name: "Done" }).click();
  await expect(editor).toHaveCount(0);
  await expect.poll(() => traySizes(page)).toEqual(["1600x1000"]);
});

test("a failed message shows its @Photo chips before Vendetta has it, and Send again names the same photos", async ({ page }) => {
  const frames = sentFrames(page, ["send"]);
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/fail?request=send&message=${encodeURIComponent("Not taken")}`);
  const field = page.getByLabel("Message", { exact: true });
  await files(page).setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") });
  await library(page).setInputFiles({ name: "a.png", mimeType: "image/png", buffer: await png(page, 40, 30) });
  await expect(tray(page)).toHaveCount(2);
  await field.pressSequentially("Look at @");
  await page.getByRole("listbox", { name: "Mention" }).getByRole("option").first().click();
  await field.press("Enter");
  await expect.poll(() => frames.length).toBe(1);
  // Refused: only this browser's copy shows, its chip from the mention it sent.
  const sent = page.locator(".message--owner").last();
  await expect(sent.locator(".failed-mark")).toBeVisible();
  await expect(sent.getByRole("button", { name: "@Photo 2" })).toBeVisible();
  await expect(sent).not.toContainText("Vendetta references");
  await fetch(`${MOCK}/fail?request=send&clear`);
  await sent.locator(".failed-mark").click();
  await expect.poll(() => frames.length).toBe(2);
  expect(frames[1]).toMatchObject({ text: "Look at @Photo 2", mentions: [{ kind: "photo", id: "2" }] });
  await expect(page.locator(".message--owner").last().getByRole("button", { name: "@Photo 2" })).toBeVisible();
});

test("the new chat's attached photo opens in the editor, and Done puts the edited one in its place", async ({ page }) => {
  await open(page, "#/");
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await expect(screen).toBeVisible();
  const buffer = await png(page, 400, 300);
  await screen.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "a.png", mimeType: "image/png", buffer });
  await expect(screen.locator(".tray__item")).toHaveCount(1);
  await expect.poll(() => traySizes(page)).toEqual(["400x300"]);
  await screen.getByRole("button", { name: "Edit a.png" }).click();
  const editor = page.getByRole("dialog", { name: "Edit photo" });
  await expect(editor).toBeVisible();
  // Escape closes the editor alone; the new chat stays.
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
  await expect(screen).toBeVisible();
  await screen.getByRole("button", { name: "Edit a.png" }).click();
  await expect(editor).toBeVisible();
  await editor.getByRole("button", { name: "Turn" }).click();
  await editor.getByRole("button", { name: "Done" }).click();
  await expect(editor).toHaveCount(0);
  await expect(screen).toBeVisible();
  await expect.poll(() => traySizes(page)).toEqual(["300x400"]);
});
