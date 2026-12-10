// Schedules dialog checks, deleting from History, and chat pictures (an upload needs a browser canvas). The rest: src/ui/overview-history.test.tsx.
import { expect } from "@playwright/test";
import { MOCK, open, row, test } from "./helpers";

test("says a one-time run has passed instead of adding it", async ({ page }) => {
  await open(page, "#/schedules/vendetta");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("past-once");
  await dialog.getByRole("radio", { name: "Once" }).click();
  await dialog.getByLabel("Prompt").fill("Say hello");
  await dialog.getByLabel("At", { exact: true }).fill("2020-01-02T09:00");
  await expect(dialog.getByText(/has passed$/)).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Add" })).toBeDisabled();
  const later = new Date(Date.now() + 2 * 86_400_000);
  const local = new Date(later.getTime() - later.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
  await dialog.getByLabel("At", { exact: true }).fill(local);
  await expect(dialog.getByText(/has passed$/)).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Add" })).toBeEnabled();
});

test("fills a new schedule's folder from its project, until one is typed", async ({ page }) => {
  await open(page, "#/schedules/vendetta");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Project")).toHaveValue("vendetta");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/home/me/projects/vendetta");
  await dialog.getByLabel("Project").fill("dot");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/home/me/projects/dot");
  await dialog.getByLabel("Folder").fill("/srv/elsewhere");
  await dialog.getByLabel("Project").fill("vendetta");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/srv/elsewhere");
});

test("deletes an exited conversation from History with its chat, after saying what goes", async ({ page }) => {
  await open(page, "#/", { showExited: "true" }, { "agents.delete_plan": 1000, "agents.delete": 1000 });
  await fetch(`${MOCK}/exit?topic=t5`);
  await expect(row(page, "Product photos")).toBeVisible();
  await page.getByRole("radio", { name: "History" }).click();
  // Live conversations are deleted from their chats; only exited ones offer it here.
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).locator(".row__link")).toBeVisible();
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).getByRole("button", { name: "Delete Checkout copy" })).toHaveCount(0);
  const entry = page.locator(".row--history", { hasText: "Product photos" });
  await entry.hover();
  await entry.getByRole("button", { name: "Delete Product photos" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toHaveText("Delete Product photos?");
  await expect(dialog).toContainText("Files on disk stay.");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(entry.getByRole("status", { name: "Deleting Product photos" })).toBeVisible();
  await expect(entry).toHaveCount(0);
  await expect(page.locator(".toast")).toHaveText("Deleted Product photos");
  await page.getByRole("radio", { name: "Chats" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  // Listed again, history no longer has it.
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Personal coach" })).toBeVisible();
  await expect(page.locator(".row--history", { hasText: "Product photos" })).toHaveCount(0);
});

test("sets a chat's picture to an emoji or an uploaded image wherever the chat shows, and removes it", async ({ page }) => {
  const pictures: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === "avatar") pictures.push(frame.args);
      } catch {}
    }),
  );
  await open(page, "#/topic/t4", {}, { "agents.avatar": 800 });
  const listed = row(page, "Checkout copy").locator(".chat-mark");
  const header = page.locator(".chat__head .chat-mark");
  // No picture: the state alone, without initials.
  await expect(listed).toHaveText("");
  await expect(listed.locator(".state-dot")).toHaveCount(1);
  // Typed or pasted, only the last emoji stays.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { level: 2 })).toHaveText("Chat picture");
  await expect(dialog.getByRole("heading", { level: 3 })).toHaveText(["Smileys & people", "Animals & nature", "Food", "Activities & travel", "Objects & tools", "Symbols"]);
  expect(await dialog.locator(".picture__pick").count()).toBeGreaterThanOrEqual(150);
  await expect(dialog.getByRole("button", { name: "Remove picture" })).toHaveCount(0);
  const field = dialog.getByRole("textbox", { name: "Any other emoji" });
  await field.fill("hi 🦊 there 🚀");
  await expect(field).toHaveValue("🚀");
  await field.pressSequentially("ab");
  await expect(field).toHaveValue("🚀");
  await expect(dialog.locator(".picture__preview .avatar__emoji")).toHaveText("🚀");
  await dialog.getByRole("button", { name: "Use emoji" }).click();
  await expect(dialog.getByRole("button", { name: "Use emoji" })).toHaveAttribute("aria-busy", "true");
  await expect(dialog).toHaveCount(0);
  await expect(listed.locator(".avatar__emoji")).toHaveText("🚀");
  await expect(listed.locator(".state-dot")).toHaveCount(1);
  await expect(header.locator(".avatar__emoji")).toHaveText("🚀");
  await expect(page.locator(".inspector__card .avatar__emoji")).toHaveText("🚀");
  // From the chat's own menu, a listed emoji is the picture at once.
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await expect(field).toHaveValue("");
  await expect(dialog.getByRole("button", { name: "🚀", exact: true })).toHaveAttribute("aria-pressed", "true");
  const fox = dialog.getByRole("region", { name: "Animals & nature" }).getByRole("button", { name: "🦊", exact: true });
  await fox.click();
  await expect(fox).toHaveAttribute("aria-busy", "true");
  await expect(dialog).toHaveCount(0);
  await expect(header.locator(".avatar__emoji")).toHaveText("🦊");
  await expect(listed.locator(".avatar__emoji")).toHaveText("🦊");
  // A file that is no image is refused here.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await dialog.locator("input[type=file]").setInputFiles({ name: "broken.png", mimeType: "image/png", buffer: Buffer.from("not an image") });
  await expect(page.locator(".toast--error")).toHaveText("That file is not an image this browser can read.");
  await expect(dialog).toBeVisible();
  // An uploaded image goes as its centered square, at most 512 a side, in JPEG.
  const png = await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 900;
    canvas.height = 600;
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#d22";
    context.fillRect(0, 0, 900, 600);
    context.fillStyle = "#22d";
    context.fillRect(150, 0, 600, 600);
    return canvas.toDataURL("image/png").split(",")[1];
  });
  await dialog.locator("input[type=file]").setInputFiles({ name: "me.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await expect(dialog).toHaveCount(0);
  const image = listed.locator("img.avatar__image");
  await expect(image).toBeVisible();
  await expect(header.locator("img.avatar__image")).toBeVisible();
  const shown = await image.evaluate((img: HTMLImageElement) => {
    const canvas = document.createElement("canvas");
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    const context = canvas.getContext("2d")!;
    context.drawImage(img, 0, 0);
    // A corner of the square: the red sides were cropped away.
    const [r, , b] = context.getImageData(2, 2, 1, 1).data;
    return { width: img.naturalWidth, height: img.naturalHeight, blue: b > 150 && r < 100 };
  });
  expect(shown).toEqual({ width: 512, height: 512, blue: true });
  const sent = pictures.at(-1)!;
  expect(sent.mime).toBe("image/jpeg");
  expect(String(sent.image).startsWith("data:")).toBe(false);
  expect([...Buffer.from(String(sent.image), "base64").subarray(0, 3)]).toEqual([0xff, 0xd8, 0xff]);
  // History shows it too, and so does the chat list after a reload.
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).locator("img.avatar__image")).toBeVisible();
  await page.getByRole("radio", { name: "Chats" }).click();
  await page.reload();
  await expect(row(page, "Checkout copy").locator("img.avatar__image")).toBeVisible();
  // Removing it brings back the initials.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await expect(dialog.locator(".picture__preview img.avatar__image")).toBeVisible();
  await dialog.getByRole("button", { name: "Remove picture" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(listed).toHaveText("");
  await expect(listed.locator("img")).toHaveCount(0);
  expect(pictures.at(-1)).toEqual({ topic: "t4" });
});

test("gives Master's chat a picture, but not the root chat", async ({ page }) => {
  await open(page, "#/topic/master");
  await page.getByRole("main", { name: "Master" }).getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Rename" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "🤖", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(row(page, "Master").locator(".chat-mark.is-master .avatar__emoji")).toHaveText("🤖");
  await expect(page.locator(".chat__head .avatar__emoji")).toHaveText("🤖");
  await page.goto("/#/root");
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Agents" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Change picture…" })).toHaveCount(0);
});
