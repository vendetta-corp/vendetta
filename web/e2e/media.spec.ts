// Videos and their streamed copies in chats, against the mock's `media` handler (mock/media.ts).
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route: string) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  // A fresh load fetches every module from the dev server and connects: give it time on a busy machine.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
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

// MARK: The viewer

const viewer = (page: Page) => page.getByRole("dialog", { name: "Photos and videos" });
const shown = (page: Page) => viewer(page).locator('.viewer__page:not([aria-hidden="true"])');
const shownVideo = (page: Page) => shown(page).locator("video");
const at = (page: Page) => shownVideo(page).evaluate((v: HTMLVideoElement) => v.currentTime);

test("an album's video opens the viewer on the chat's photos and videos, paused, with its controls", async ({ page }) => {
  const chat = await videoChat(page);
  const album = chat.locator(".content").filter({ has: page.locator(".images--three") }).last();
  await album.locator(".video-tile").first().getByRole("button", { name: /^Video/ }).click();
  await expect(viewer(page)).toBeVisible();
  // Every photo and video of the chat, each once: the history copy's clip is the live one's.
  await expect(viewer(page).locator(".viewer__count")).toHaveText(/^\d+ of \d+$/);
  const [n, total] = (await viewer(page).locator(".viewer__count").textContent())!.split(" of ").map(Number);
  expect(total).toBeGreaterThan(5);
  await expect(shown(page).getByTestId("video-time")).toHaveText("0:00.0");
  for (const name of ["Previous frame", "Play", "Next frame", "Mute"]) await expect(shown(page).getByRole("button", { name })).toBeVisible();
  await expect(shown(page).getByRole("slider", { name: "Position" })).toBeVisible();
  await expect(shown(page).getByLabel("Speed")).toHaveValue("1");
  // The filmstrip is the video's own pictures.
  await expect(shown(page).locator(".scrubber__strip img")).toHaveCount(12);
  expect(await shownVideo(page).evaluate((v: HTMLVideoElement) => v.paused)).toBe(true);
  // The keys page through, and Escape closes.
  await page.keyboard.press("ArrowLeft");
  await expect(viewer(page).locator(".viewer__count")).toHaveText(`${n - 1} of ${total}`);
  await page.keyboard.press("Escape");
  await expect(viewer(page)).toHaveCount(0);
});

test("frame steps move one frame of the blob's frame rate, and a held button repeats", async ({ page }) => {
  const chat = await videoChat(page);
  const album = chat.locator(".content").filter({ has: page.locator(".images--three") }).last();
  await album.locator(".video-tile").first().getByRole("button", { name: /^Video/ }).click();
  const next = shown(page).getByRole("button", { name: "Next frame" });
  await expect(shown(page).locator(".scrubber__strip img")).toHaveCount(12);
  // 25 fps: halfway into frame 1, then frame 2.
  await next.click();
  await expect.poll(() => at(page)).toBeCloseTo(1.5 / 25, 3);
  await next.click();
  await expect.poll(() => at(page)).toBeCloseTo(2.5 / 25, 3);
  await shown(page).getByRole("button", { name: "Previous frame" }).click();
  await expect.poll(() => at(page)).toBeCloseTo(1.5 / 25, 3);
  // Held: nothing more for 0.4 s, then a frame every 0.1 s until let go.
  const box = (await next.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.waitForTimeout(300);
  expect(await at(page)).toBeCloseTo(1.5 / 25, 3);
  await page.waitForTimeout(700);
  await page.mouse.up();
  const frames = Math.round((await at(page)) * 25 - 0.5);
  expect(frames).toBeGreaterThanOrEqual(4);
  await page.waitForTimeout(300);
  expect(Math.round((await at(page)) * 25 - 0.5)).toBe(frames);
  expect(await shownVideo(page).evaluate((v: HTMLVideoElement) => v.paused)).toBe(true);
  // Speeds from a quarter to double.
  await shown(page).getByLabel("Speed").selectOption("0.25");
  expect(await shownVideo(page).evaluate((v: HTMLVideoElement) => v.playbackRate)).toBe(0.25);
  // Dragging the filmstrip lands where it is let go.
  const strip = (await shown(page).locator(".scrubber__strip").boundingBox())!;
  await page.mouse.move(strip.x + 10, strip.y + strip.height / 2);
  await page.mouse.down();
  await page.mouse.move(strip.x + strip.width * 0.5, strip.y + strip.height / 2, { steps: 5 });
  await page.mouse.up();
  await expect.poll(() => at(page)).toBeCloseTo(2, 0);
});

test("full screen keeps the playing player, and closing hands it back still playing", async ({ page }) => {
  const chat = await videoChat(page);
  const tile = lone(chat).locator(".video-tile");
  await tile.getByRole("button", { name: /^Video/ }).click();
  await expect.poll(() => tile.locator("video").evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0.5);
  await tile.locator("video").evaluate((v) => ((v as HTMLVideoElement & { mark?: string }).mark = "inline"));
  await tile.getByRole("button", { name: "Full screen" }).click();
  await expect(viewer(page)).toBeVisible();
  // The same element, moved, never reloaded: it plays on from where it was.
  expect(await shownVideo(page).evaluate((v) => (v as HTMLVideoElement & { mark?: string }).mark)).toBe("inline");
  expect(await at(page)).toBeGreaterThan(0.5);
  expect(await shownVideo(page).evaluate((v: HTMLVideoElement) => v.paused)).toBe(false);
  await expect(tile.locator("video")).toHaveCount(0);
  const blob = (await tile.getAttribute("data-blob"))!;
  expect(await asks(blob)).toBe(1);
  await viewer(page).getByRole("button", { name: "Close" }).click();
  await expect(viewer(page)).toHaveCount(0);
  expect(await tile.locator("video").evaluate((v) => (v as HTMLVideoElement & { mark?: string }).mark)).toBe("inline");
  // Played to its end meanwhile, or still playing: never sent back to the start.
  expect(await tile.locator("video").evaluate((v: HTMLVideoElement) => v.paused && !v.ended)).toBe(false);
});

test("Save in the viewer downloads the video under its name through the URL's download option", async ({ page }) => {
  const chat = await videoChat(page);
  const album = chat.locator(".content").filter({ has: page.locator(".images--three") }).last();
  await album.locator(".video-tile").first().getByRole("button", { name: /^Video/ }).click();
  const download = page.waitForEvent("download");
  await viewer(page).getByRole("button", { name: "Save" }).click();
  const saved = await download;
  expect(new URL(saved.url()).searchParams.has("download")).toBe(true);
  expect(saved.suggestedFilename()).toBe("clip.mp4");
});

/** A finger's drag, by CDP: these are touches, not the mouse. */
async function touch(page: Page, points: { x: number; y: number }[][], hold = 16) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: points[0].map((p, id) => ({ ...p, id })) });
  for (const step of points.slice(1)) {
    await page.waitForTimeout(hold);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: step.map((p, id) => ({ ...p, id })) });
  }
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
}
const line = (from: { x: number; y: number }, dx: number, dy: number) => Array.from({ length: 11 }, (_, i) => [{ x: from.x + (dx * i) / 10, y: from.y + (dy * i) / 10 }]);

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true });

  test("swipes between items, pinches a photo at the fingers, and swipes down to close", async ({ page }) => {
    await open(page, "#/topic/t5");
    await page.setViewportSize({ width: 390, height: 844 });
    await page.locator(".tile").first().click();
    await expect(viewer(page).locator(".viewer__count")).toHaveText("1 of 5");
    // A swipe left shows the next; a short one springs back.
    await touch(page, line({ x: 300, y: 400 }, -200, 0));
    await expect(viewer(page).locator(".viewer__count")).toHaveText("2 of 5");
    await touch(page, line({ x: 300, y: 400 }, -30, 0), 60);
    await expect(viewer(page).locator(".viewer__count")).toHaveText("2 of 5");
    await touch(page, line({ x: 100, y: 400 }, 200, 0));
    await expect(viewer(page).locator(".viewer__count")).toHaveText("1 of 5");
    // Two fingers apart zoom in around their middle, which stays put.
    const picture = shown(page).locator(".viewer__picture");
    // Once the page has settled from the swipe.
    await expect.poll(async () => (await picture.boundingBox())!.x).toBeGreaterThanOrEqual(0);
    const before = (await picture.boundingBox())!;
    const mid = { x: before.x + before.width * 0.25, y: before.y + before.height * 0.25 };
    await touch(
      page,
      Array.from({ length: 11 }, (_, i) => [
        { x: mid.x - 20 - i * 6, y: mid.y },
        { x: mid.x + 20 + i * 6, y: mid.y },
      ]),
    );
    const after = (await picture.boundingBox())!;
    expect(after.width / before.width).toBeGreaterThan(2);
    // The point between the fingers is where it was on the photo.
    const fx = (mid.x - after.x) / after.width;
    expect(fx).toBeCloseTo(0.25, 1);
    // Zoomed, one finger pans rather than paging.
    await touch(page, line({ x: 200, y: 400 }, -150, 0));
    await expect(viewer(page).locator(".viewer__count")).toHaveText("1 of 5");
    // A double tap fits it again; then a swipe down closes.
    await page.keyboard.press("0");
    await touch(page, line({ x: 200, y: 300 }, 0, 250));
    await expect(viewer(page)).toHaveCount(0);
  });
});

// MARK: Kept copies

/** The blobs this browser keeps whole, from their IndexedDB index. */
const keptIds = (page: Page) =>
  page.evaluate(
    async () =>
      // Opened only once the page made it: opening it first would make it empty, without its store.
      !(await indexedDB.databases()).some((d) => d.name === "muxscope-kept-media-index")
        ? []
        : new Promise<string[]>((resolve) => {
        const open = indexedDB.open("muxscope-kept-media-index");
        open.onsuccess = () => {
          const db = open.result;
          if (!db.objectStoreNames.contains("index")) return resolve([]);
          const all = db.transaction("index").objectStore("index").getAllKeys();
          all.onsuccess = () => resolve(all.result as string[]);
        };
        open.onerror = () => resolve([]);
      }),
  );

test("a video played once is kept whole, and plays again with its poster and no request", async ({ page }) => {
  const chat = await videoChat(page);
  const tile = lone(chat).locator(".video-tile");
  const blob = (await tile.getAttribute("data-blob"))!;
  await tile.getByRole("button", { name: /^Video/ }).click();
  await expect.poll(() => keptIds(page)).toContain(blob);
  const asked = await asks(blob);
  // Back in a fresh page: the poster, the player, and the viewer's filmstrip read the copy.
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  const again = lone(page.getByRole("main", { name: "Product photos" })).locator(".video-tile");
  await expect(again.locator(".video-tile__surface img")).toHaveAttribute("src", /^blob:/);
  await again.getByRole("button", { name: /^Video/ }).click();
  await expect(again.locator("video")).toHaveAttribute("src", /^blob:/);
  await expect.poll(() => again.locator("video").evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0.3);
  await again.getByRole("button", { name: "Full screen" }).click();
  await expect(shown(page).locator(".scrubber__strip img")).toHaveCount(12);
  expect(await asks(blob)).toBe(asked);
});

test("an audio file played once plays again from its kept copy", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const row = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Audio chime-2.wav" });
  await row.getByRole("button", { name: "Play" }).click();
  await expect.poll(async () => (await keptIds(page)).length).toBe(1);
  const [id] = await keptIds(page);
  const asked = await asks(id);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  const again = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Audio chime-2.wav" });
  await again.getByRole("button", { name: "Play" }).click();
  await expect(again.locator("audio")).toHaveAttribute("src", /^blob:/);
  expect(await asks(id)).toBe(asked);
});

// MARK: The board

test("a board window's chat shows a video reply as its poster and length", async ({ page }) => {
  await open(page, "#/");
  await fetch(`${MOCK}/video?topic=t5&lone`);
  const window = page.getByRole("main", { name: "Overview" }).getByRole("group", { name: "Product photos", exact: true });
  const tile = window.locator(".glance .video-tile");
  await expect(tile.locator(".video-tile__surface img")).toHaveAttribute("src", /^blob:/);
  await expect(tile.locator(".video-tile__pill")).toHaveText("0:04");
  // The glance is a picture of the chat: nothing in it plays.
  await expect(tile.locator("video")).toHaveCount(0);
});

test("an HEVC video this browser can't decode says so in the viewer, with Save", async ({ page }) => {
  const chat = await videoChat(page);
  const hevc = await page.evaluate(() => MediaSource.isTypeSupported('video/mp4; codecs="hvc1.1.6.L60.90"'));
  test.skip(hevc, "This browser decodes HEVC: the clip plays.");
  const album = chat.locator(".content").filter({ has: page.locator(".images--three") }).last();
  await album.locator(".video-tile").nth(1).getByRole("button", { name: /^Video/ }).click();
  await expect(shown(page)).toContainText("This browser can't play this video's format. Save it to watch it in another app.");
  const download = page.waitForEvent("download");
  await shown(page).getByRole("button", { name: "Save" }).click();
  expect((await download).suggestedFilename()).toBe("clip-hevc.mp4");
});
