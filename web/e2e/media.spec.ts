// Videos and their streamed copies in chats, against the mock's `media` handler (mock/media.ts).
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route: string) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
}

/** How many `media` requests a blob got. */
async function asks(blob: string): Promise<number> {
  return ((await (await fetch(`${MOCK}/media-asks`)).json()) as Record<string, number>)[blob] ?? 0;
}

async function videoChat(page: Page) {
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/video?topic=t5`);
  return page.getByRole("main", { name: "Product photos" });
}

/** The lone clip's message: the live video message after "Here are the cuts.", before the one no browser plays. */
const lone = (chat: ReturnType<Page["getByRole"]>) => chat.locator(".content").filter({ has: chat.page().locator(".images--single .video-tile") }).first();

test("a video plays in place from its poster, asking for one URL for poster and player, streamed in ranges", async ({ page }) => {
  const chat = await videoChat(page);
  const tile = lone(chat).locator(".video-tile");
  await expect(tile.getByRole("button", { name: "Video, 0:04" })).toBeVisible();
  // The poster is the video's own frame, drawn on a canvas.
  await expect(tile.locator(".video-tile__surface img")).toHaveAttribute("src", /^blob:/);
  await expect(tile.locator(".video-tile__pill")).toHaveText("0:04");
  const blob = await tile.getAttribute("data-blob");
  await tile.getByRole("button", { name: "Video, 0:04" }).click();
  await expect.poll(() => tile.locator("video").evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0.3);
  await expect(tile.getByRole("button", { name: "Mute" })).toBeVisible();
  await expect(tile.getByRole("button", { name: "Full screen" })).toBeVisible();
  // The poster's URL serves the player too: one grant per blob.
  expect(await asks(blob!)).toBe(1);
  const ranges: string[] = await (await fetch(`${MOCK}/media-ranges`)).json();
  expect(ranges.length).toBeGreaterThan(0);
  // A tap pauses; mute is the element's own.
  await tile.locator(".video-tile__surface").click();
  await expect.poll(() => tile.locator("video").evaluate((v: HTMLVideoElement) => v.paused)).toBe(true);
  await tile.getByRole("button", { name: "Mute" }).click();
  expect(await tile.locator("video").evaluate((v: HTMLVideoElement) => v.muted)).toBe(true);
  await expect(tile.getByRole("button", { name: "Unmute" })).toBeVisible();
});

test("an album mixes photos and videos as tiles, never a document row", async ({ page }) => {
  const chat = await videoChat(page);
  const album = chat.locator(".content").filter({ has: chat.page().locator(".images--three") }).last();
  await expect(album.locator(".video-tile")).toHaveCount(2);
  await expect(album.getByRole("button", { name: "Open photo" })).toHaveCount(1);
  await expect(album.locator(".document")).toHaveCount(0);
});

test("a history reply shows its photo and video under its text, and a removed copy reads No longer kept", async ({ page }) => {
  const chat = await videoChat(page);
  const reply = chat.locator(".content", { hasText: "Here are the cuts: clip and the album." });
  await expect(reply.locator(".images")).toBeVisible();
  await expect(reply.getByRole("button", { name: "Open photo" })).toHaveCount(1);
  await expect(reply.locator(".video-tile")).toHaveCount(2);
  await expect(reply.locator(".video-tile.is-gone")).toContainText("No longer kept");
  // The text comes first, the media under it.
  const order = await reply.evaluate((el) => [...el.children].map((c) => c.className));
  expect(order.findIndex((c) => c.includes("markdown") || c.includes("plain"))).toBeLessThan(order.findIndex((c) => c.includes("images")));
});

test("a URL that answers 404 is asked for again, and plays", async ({ page }) => {
  const chat = await videoChat(page);
  const tile = lone(chat).locator(".video-tile");
  await expect(tile.locator(".video-tile__surface img")).toHaveAttribute("src", /^blob:/);
  const blob = (await tile.getAttribute("data-blob"))!;
  expect(await asks(blob)).toBe(1);
  // The URL the poster used stops working before the player uses it; routed, the browser's cache never answers for it.
  await page.route("**/media/**", (route) => route.continue());
  await fetch(`${MOCK}/media-revoke`);
  await tile.getByRole("button", { name: /^Video/ }).click();
  await expect.poll(() => tile.locator("video").evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0.3);
  expect(await asks(blob)).toBe(2);
});

test("a copy Muxscope removed since reads No longer kept when played", async ({ page }) => {
  const chat = await videoChat(page);
  const tile = lone(chat).locator(".video-tile");
  const blob = (await tile.getAttribute("data-blob"))!;
  await expect(tile.locator(".video-tile__surface img")).toHaveAttribute("src", /^blob:/);
  await page.route("**/media/**", (route) => route.continue());
  await fetch(`${MOCK}/media-gone?blob=${blob}`);
  await tile.getByRole("button", { name: /^Video/ }).click();
  await expect(tile).toContainText("No longer kept");
});

test("a video this browser can't play says so and offers Save", async ({ page }) => {
  const chat = await videoChat(page);
  const tile = chat.locator(".content").last().locator(".video-tile");
  await tile.getByRole("button", { name: /^Video/ }).click();
  await expect(tile).toContainText("This browser can't play this video's format.");
  const download = page.waitForEvent("download");
  await tile.getByRole("button", { name: "Save" }).click();
  expect((await download).suggestedFilename()).toBe("broken.mp4");
});
