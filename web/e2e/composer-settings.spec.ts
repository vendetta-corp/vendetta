// What needs a browser: a chat opening scrolled to its end and keeping it, the @ list at its top, a photo decoded as it
// attaches, Settings scrolled to Connections, and a page's own script in full size. Mentions,
// slash commands, settings, and links: src/ui/composer-settings.test.tsx.
import { expect } from "@playwright/test";
import { chatAtRest, open, pageShown, settled, test } from "./helpers";

test("opens a chat fully scrolled to its newest message", async ({ page }) => {
  await open(page, "#/topic/t1");
  await expect(page.locator(".message").last()).toBeVisible();
  await chatAtRest(page);
  const gap = await page.locator(".chat__scroll").evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  expect(gap).toBeLessThan(2);
  const last = await page.locator(".message").last().boundingBox();
  const composer = await page.locator(".composer").boundingBox();
  expect(last!.y + last!.height).toBeLessThanOrEqual(composer!.y);
});

test("the @ list opens at its first row, on the chat's project, and again for another word", async ({ page }) => {
  await open(page, "#/topic/t14");
  await page.getByRole("textbox", { name: "Message" }).click();
  await page.keyboard.type("@");
  const list = page.getByRole("listbox", { name: "Mention" });
  const first = list.getByRole("option").first();
  await expect(page.getByRole("group", { name: "Projects" }).getByRole("button", { pressed: true })).toHaveText("docs-site");
  await expect(first).toBeInViewport({ ratio: 1 });
  expect(await list.evaluate((el) => el.scrollTop)).toBe(0);
  // Every project's, scrolled away, then another letter: its first match shows.
  await page.getByRole("group", { name: "Projects" }).getByRole("button", { name: "All" }).click();
  await list.evaluate((el) => (el.scrollTop = el.scrollHeight));
  expect(await list.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  await page.keyboard.type("e");
  await expect.poll(() => list.evaluate((el) => el.scrollTop)).toBe(0);
  await expect(first).toBeInViewport({ ratio: 1 });
});

test("a chat whose pages load as it opens still opens at its end", async ({ page }) => {
  // Its pages grow after the chat first scrolled to its end; that scroll's late report is no reader leaving it.
  await page.setViewportSize({ width: 1440, height: 900 });
  for (let attempt = 0; attempt < 4; attempt++) {
    await open(page, "#/topic/t7");
    await expect(page.locator(".page-card iframe")).toHaveCount(2);
    await chatAtRest(page);
    const gap = await page.locator(".chat__scroll").evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
    expect(gap).toBeLessThan(2);
    await expect(page.getByRole("group", { name: "Alert" })).toBeInViewport();
  }
});

test("a chat opened from a link keeps its end in view as content grows there", async ({ page }) => {
  await open(page, "#/topic/t1");
  const scroller = page.locator(".chat__scroll");
  await expect(page.locator(".message").last()).toBeVisible();
  await chatAtRest(page);
  await page.locator(".chat__item").last().evaluate((el) => ((el as HTMLElement).style.paddingBottom = "160px"));
  await expect.poll(() => scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
});

test("a thinking block opened at the end grows in place, below what shows", async ({ page }) => {
  // Low enough that the chat scrolls.
  await page.setViewportSize({ width: 1600, height: 620 });
  await open(page, "#/topic/t1");
  const scroller = page.locator(".chat__scroll");
  await expect(page.locator(".message").last()).toBeVisible();
  await chatAtRest(page);
  // Its thoughts are one line until opened; then each folds and unfolds itself.
  await page.locator(".tool-run", { hasText: "Thought" }).last().locator(".tool-run__line").click();
  const thinking = page.locator(".tool-run").getByRole("group", { name: "Thinking" }).filter({ has: page.getByRole("button", { name: "Thinking" }) }).last();
  await thinking.scrollIntoViewIfNeeded();
  await settled(page);
  const view = (await scroller.boundingBox())!;
  const before = (await thinking.boundingBox())!;
  expect(before.y).toBeGreaterThanOrEqual(view.y);
  expect(before.y + before.height).toBeLessThanOrEqual(view.y + view.height);
  await thinking.locator(".thinking__text").click();
  await expect(thinking.locator(".thinking__text")).not.toHaveClass(/is-clamped/);
  await settled(page);
  expect((await thinking.boundingBox())!.y).toBeCloseTo(before.y, 0);
  // It grew below what shows.
  const gap = await scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  expect(gap).toBeGreaterThan(0);
});

test("attaches photos by dropping or pasting files", async ({ page }) => {
  await open(page, "#/topic/t5");
  const png = await page.evaluate(async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 40;
    canvas.height = 30;
    canvas.getContext("2d")!.fillRect(0, 0, 40, 30);
    return canvas.toDataURL("image/png").split(",")[1];
  });
  await page.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await page.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "b.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await expect(page.locator(".tray__item")).toHaveCount(2);
  await page.getByRole("button", { name: "Send" }).click();
  await expect(page.locator(".message--owner .images .tile")).toHaveCount(2);
});

test("a page's reply from full size sends it, keeps the page open, and leaves the draft", async ({ page }) => {
  await open(page, "#/topic/t2");
  await page.getByLabel("Message", { exact: true }).fill("old draft");
  await page.getByRole("button", { name: "Open full size" }).click();
  const frame = page.frameLocator("dialog iframe");
  await expect(frame.getByRole("button", { name: "Top right" })).toBeVisible();
  // Shown once loaded: the page's own script, at the end of its body, has defined what the button calls.
  await pageShown(page.getByRole("dialog"));
  expect((await page.locator("dialog iframe").boundingBox())!.height).toBeGreaterThan(400);
  await frame.getByRole("button", { name: "Top right" }).click();
  const panel = page.getByRole("dialog").getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__text")).toHaveText("Use the top right anchor");
  await panel.getByRole("button", { name: "Dismiss" }).click();
  await expect(panel).toHaveCount(0);
  await expect(page.locator("dialog[open]")).toHaveCount(1);
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("old draft");
});
