// Captions over a video and suggestions on its subtitle cues, against the mock's subtitled video.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route = "#/topic/t4") {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
}

/** The media requests the page sent, by blob. */
function mediaRequests(page: Page): string[] {
  const asked: string[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", (f) => {
      const frame = JSON.parse(String(f.payload));
      if (frame.type === "media") asked.push(frame.blob);
    }),
  );
  return asked;
}

/** The subtitled video's editor, opened from the chat. */
async function editor(page: Page) {
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await chat.getByRole("group", { name: "Subtitles of count.mp4" }).getByRole("button", { name: /Suggest changes|Suggestions/ }).click();
  const dialog = page.getByRole("dialog", { name: "count.mp4" });
  await expect(dialog.getByTestId("subs-video")).toBeVisible();
  await expect.poll(() => dialog.getByTestId("subs-video").evaluate((v: HTMLVideoElement) => v.readyState)).toBeGreaterThan(0);
  return dialog;
}

async function seek(dialog: ReturnType<Page["getByRole"]>, seconds: number) {
  await dialog.getByTestId("subs-video").evaluate((v: HTMLVideoElement, s) => {
    v.currentTime = s;
  }, seconds);
}

test("captions start off, follow the chosen track at the play head, and stay chosen for that video", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const asked = mediaRequests(page);
  await open(page);
  const id = await (await fetch(`${MOCK}/subs?topic=t4`)).text();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.getByRole("group", { name: "Subtitles of count.mp4" })).toContainText("Narration, On-screen text · EN");
  let dialog = await editor(page);
  await seek(dialog, 1);
  // Off by default: these videos burn their captions in.
  await expect(dialog.getByRole("button", { name: "Captions off" })).toBeVisible();
  await expect(dialog.getByTestId("captions")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Captions off" }).click();
  await expect(page.getByRole("menuitemradio", { name: "Off" })).toHaveAttribute("aria-checked", "true");
  await page.getByRole("menuitemradio", { name: "Narration" }).click();
  await expect(dialog.getByRole("button", { name: "Captions, Narration" })).toBeVisible();
  await expect(dialog.getByTestId("captions")).toHaveText("One. Most people who hate them never drove one.");
  // Two lines; then a gap between cues shows nothing.
  await seek(dialog, 4);
  await expect(dialog.getByTestId("captions")).toHaveText("Two. Scroll the comments\non any post.");
  await seek(dialog, 6);
  await expect(dialog.getByTestId("captions")).toHaveCount(0);
  // Escaped text reads as the agent wrote it.
  await seek(dialog, 13);
  await expect(dialog.getByTestId("captions")).toHaveText("Four & more <3");
  // The other track.
  await dialog.getByRole("button", { name: "Captions, Narration" }).click();
  await page.getByRole("menuitemradio", { name: "On-screen text · EN" }).click();
  await seek(dialog, 10);
  await expect(dialog.getByTestId("captions")).toHaveText("Link in bio");
  // While playing, the captions follow.
  await seek(dialog, 0);
  await dialog.getByTestId("subs-video").evaluate((v: HTMLVideoElement) => {
    v.muted = true;
    return v.play();
  });
  await expect(dialog.getByTestId("captions")).toHaveText("50% OFF");
  await dialog.getByTestId("subs-video").evaluate((v: HTMLVideoElement) => v.pause());
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);

  // Kept across a reload; the tracks are kept too, so nothing is asked for again but the video.
  const before = asked.filter((blob) => blob !== id).length;
  expect(before).toBe(2);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  dialog = await editor(page);
  await seek(dialog, 10);
  await expect(dialog.getByRole("button", { name: "Captions, On-screen text · EN" })).toBeVisible();
  await expect(dialog.getByTestId("captions")).toHaveText("Link in bio");
  // The cue list loads both tracks: from this browser's copies.
  await expect(dialog.getByTestId("cue-1")).toBeVisible();
  expect(asked.filter((blob) => blob !== id).length).toBe(before);
  // Off again.
  await dialog.getByRole("button", { name: "Captions, On-screen text · EN" }).click();
  await page.getByRole("menuitemradio", { name: "Off" }).click();
  await expect(dialog.getByTestId("captions")).toHaveCount(0);
  expect(await page.evaluate(() => localStorage.getItem("muxscope.captionChoices"))).toBe("{}");
  expect(errors).toEqual([]);
});

test("suggests changes cue by cue: change with its length, remove, add after or at the play head, and note, numbered as made", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open(page);
  await fetch(`${MOCK}/subs?topic=t4`);
  const dialog = await editor(page);
  const panel = dialog.getByRole("region", { name: "Cues" });
  // The narration's cues first, each with its number, times, and words.
  await expect(panel.getByRole("radio", { name: "Narration" })).toHaveAttribute("aria-checked", "true");
  await expect(panel.getByTestId("cue-2")).toContainText("0:03.0–0:05.4");
  await expect(panel.getByTestId("cue-2")).toContainText("Two. Scroll the comments");
  // A tap goes to the cue.
  await panel.getByTestId("cue-3").getByRole("button", { name: /Go to cue 3/ }).click();
  await expect.poll(() => dialog.getByTestId("subs-video").evaluate((v: HTMLVideoElement) => v.currentTime)).toBeCloseTo(8.2, 1);

  // Change cue 1: pre-filled, its rough length beside its own, amber once it won't fit.
  const menu = async (cue: number, item: string) => {
    await panel.getByRole("button", { name: `Suggest a change to cue ${cue}` }).click();
    await page.getByRole("menuitem", { name: item, exact: true }).click();
  };
  await menu(1, "Change");
  let sheet = page.getByRole("dialog", { name: "Change cue 1" });
  await expect(sheet.getByTestId("cue-current")).toHaveText("One. Most people who hate them never drove one.");
  await expect(sheet.getByTestId("cue-text")).toHaveValue("One. Most people who hate them never drove one.");
  await expect(sheet.getByTestId("cue-length")).toHaveText("≈ 2.5 s / 2.5 s");
  await sheet.getByTestId("cue-text").fill("One. Most never drove one.");
  await expect(sheet.getByTestId("cue-length")).toHaveText("≈ 1.4 s / 2.5 s");
  await expect(sheet.getByTestId("cue-length")).not.toHaveClass(/is-long/);
  await sheet.getByTestId("cue-text").fill("One. Most people who hate them have never driven one, not even once, ever.");
  await expect(sheet.getByTestId("cue-length")).toHaveText("≈ 3.9 s / 2.5 s · longer than the cue");
  await expect(sheet.getByTestId("cue-length")).toHaveClass(/is-long/);
  await sheet.getByTestId("cue-text").fill("One. Most never drove one.");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-1")).toContainText("One. Most never drove one.");
  await expect(panel.getByTestId("cue-1").locator("s")).toHaveText("One. Most people who hate them never drove one.");
  await expect(dialog.getByTestId("subs-status")).toHaveText("1 suggestion");

  // Changed back to its own words: no mark.
  await menu(1, "Change");
  sheet = page.getByRole("dialog", { name: "Change cue 1" });
  await expect(sheet.getByTestId("cue-text")).toHaveValue("One. Most never drove one.");
  await sheet.getByTestId("cue-text").fill(" One. Most people who hate them never drove one. ");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-1").locator("s")).toHaveCount(0);
  await expect(dialog.getByTestId("subs-status")).toHaveText("Suggest a change from a cue's menu.");

  // Remove cue 2, with a note.
  await menu(2, "Remove");
  sheet = page.getByRole("dialog", { name: "Remove cue 2" });
  await sheet.getByTestId("cue-note").fill("too much");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-2")).toContainText("Remove");
  await expect(panel.getByTestId("cue-2")).toContainText("too much");

  // Add a cue after cue 3: the track's median rate, never amber.
  await menu(3, "Add after");
  sheet = page.getByRole("dialog", { name: "New cue after 3" });
  await expect(sheet.getByTestId("cue-text")).toHaveValue("");
  await sheet.getByTestId("cue-text").fill("Link in bio.");
  await expect(sheet.getByTestId("cue-length")).toHaveText(/^≈ \d\.\d s$/);
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-add-2")).toContainText("New cue at 0:10.9");
  await expect(panel.getByTestId("cue-add-2")).toContainText("Link in bio.");

  // Add at the play head, on the other track.
  await panel.getByRole("radio", { name: "On-screen text · EN" }).click();
  await expect(panel.getByTestId("cue-2")).toContainText("Link in bio");
  await seek(dialog, 5);
  await menu(1, "Add at play head");
  sheet = page.getByRole("dialog", { name: "New cue at 0:05.0" });
  await sheet.getByTestId("cue-text").fill("Free shipping");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-add-3")).toContainText("Free shipping");

  // A note alone needs words.
  await menu(2, "Note");
  sheet = page.getByRole("dialog", { name: "Note on cue 2" });
  await expect(sheet.getByTestId("cue-text")).toHaveCount(0);
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(dialog.getByTestId("subs-status")).toHaveText("3 suggestions");
  await menu(2, "Note");
  sheet = page.getByRole("dialog", { name: "Note on cue 2" });
  await sheet.getByTestId("cue-note").fill("bigger");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(dialog.getByTestId("subs-status")).toHaveText("4 suggestions");

  // An added cue opens again from its row, and goes with Remove suggestion.
  await panel.getByTestId("cue-add-3").click();
  sheet = page.getByRole("dialog", { name: "New cue at 0:05.0" });
  await expect(sheet.getByTestId("cue-text")).toHaveValue("Free shipping");
  await sheet.getByRole("button", { name: "Remove suggestion" }).click();
  await expect(panel.getByTestId("cue-add-3")).toHaveCount(0);
  await expect(dialog.getByTestId("subs-status")).toHaveText("3 suggestions");

  // Kept while the page is open.
  await page.keyboard.press("Escape");
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.getByRole("group", { name: "Subtitles of count.mp4" }).getByRole("button", { name: "Suggestions (3)" })).toBeVisible();
  expect(errors).toEqual([]);
});

test("the inline player has the CC menu and draws the chosen track's captions as it plays", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open(page);
  const id = await (await fetch(`${MOCK}/subs?topic=t4`)).text();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const tile = chat.locator(`.video-tile[data-blob="${id}"]`);
  // Off until chosen, before it plays too.
  await expect(tile.getByRole("button", { name: "Captions off" })).toBeVisible();
  await tile.getByRole("button", { name: /^Video,/ }).click();
  const video = tile.locator("video");
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.readyState)).toBeGreaterThan(0);
  await video.evaluate((v: HTMLVideoElement) => {
    v.pause();
    v.currentTime = 4;
  });
  await expect(tile.getByTestId("captions")).toHaveCount(0);
  await tile.getByRole("button", { name: "Captions off" }).click();
  await page.getByRole("menuitemradio", { name: "Narration" }).click();
  await expect(tile.getByRole("button", { name: "Captions, Narration" })).toBeVisible();
  await expect(tile.getByTestId("captions")).toHaveText("Two. Scroll the comments\non any post.");
  // Playing, they follow the play head.
  await video.evaluate((v: HTMLVideoElement) => {
    v.muted = true;
    v.currentTime = 8.1;
    return v.play();
  });
  await expect(tile.getByTestId("captions")).toHaveText("Three. Most people never even drove one.");
  await video.evaluate((v: HTMLVideoElement) => v.pause());
  // The same choice shows in the video's editor: one choice per video.
  await chat.getByRole("group", { name: "Subtitles of count.mp4" }).getByRole("button", { name: "Suggest changes" }).click();
  await expect(page.getByRole("dialog", { name: "count.mp4" }).getByRole("button", { name: "Captions, Narration" })).toBeVisible();
  await page.keyboard.press("Escape");
  // Off again: nothing over the tile.
  await tile.getByRole("button", { name: "Captions, Narration" }).click();
  await page.getByRole("menuitemradio", { name: "Off" }).click();
  await expect(tile.getByTestId("captions")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("full screen has the CC menu among its actions and the captions above its controls", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open(page);
  const id = await (await fetch(`${MOCK}/subs?topic=t4`)).text();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const tile = chat.locator(`.video-tile[data-blob="${id}"]`);
  await tile.getByRole("button", { name: /^Video,/ }).click();
  await expect.poll(() => tile.locator("video").evaluate((v: HTMLVideoElement) => v.readyState)).toBeGreaterThan(0);
  await tile.getByRole("button", { name: "Full screen" }).click();
  const viewer = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(viewer).toBeVisible();
  const video = viewer.locator(".viewer__page[aria-hidden='false'] video, .viewer video").first();
  await video.evaluate((v: HTMLVideoElement) => {
    v.pause();
    v.currentTime = 10;
  });
  await expect(viewer.getByTestId("captions")).toHaveCount(0);
  await viewer.getByRole("button", { name: "Captions off" }).click();
  await page.getByRole("menuitemradio", { name: "On-screen text · EN" }).click();
  await expect(viewer.getByRole("button", { name: "Captions, On-screen text · EN" })).toBeVisible();
  const caption = viewer.locator(".viewer__caption").getByTestId("captions");
  await expect(caption).toHaveText("Link in bio");
  // Above the controls, never under them.
  const [text, controls] = await Promise.all([caption.boundingBox(), viewer.locator(".viewer__controls").boundingBox()]);
  expect(text!.y + text!.height).toBeLessThanOrEqual(controls!.y + 1);
  // And follow the play head.
  await video.evaluate((v: HTMLVideoElement) => (v.currentTime = 0.3));
  await expect(caption).toHaveText("50% OFF");
  await viewer.getByRole("button", { name: "Close" }).click();
  await expect(viewer).toHaveCount(0);
  // The choice is the video's, in the chat too.
  await expect(tile.getByRole("button", { name: "Captions, On-screen text · EN" })).toBeVisible();
  expect(errors).toEqual([]);
});
