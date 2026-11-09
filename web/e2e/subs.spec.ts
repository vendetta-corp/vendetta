// Captions over a video and suggestions on its subtitle cues, against the mock's subtitled video.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route = "#/topic/t4", features: { transcription?: boolean } = {}) {
  await fetch(`${MOCK}/reset`);
  if (features.transcription) await fetch(`${MOCK}/features?transcription=true`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  // A fresh load fetches every module from the dev server and connects: give it time on a busy machine.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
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

/** The subtitled video's tile in the chat, once sent. */
async function subtitled(page: Page) {
  const id = await (await fetch(`${MOCK}/subs?topic=t4`)).text();
  const tile = page.getByRole("main", { name: "Checkout copy" }).locator(`.video-tile[data-blob="${id}"]`);
  await expect(tile).toBeVisible();
  return { id, tile };
}

/** Plays the tile in place, then stands it at `seconds`, paused. */
async function standAt(tile: ReturnType<Page["locator"]>, seconds: number) {
  const video = tile.locator("video");
  if (!(await video.count())) await tile.getByRole("button", { name: /^Video,/ }).click();
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.readyState)).toBeGreaterThan(0);
  await video.evaluate((v: HTMLVideoElement, s) => {
    v.pause();
    v.currentTime = s;
  }, seconds);
}

/** The marks editor on the subtitled video, through full screen. */
async function editor(page: Page, tile: ReturnType<Page["locator"]>) {
  await standAt(tile, 0);
  await tile.getByRole("button", { name: "Full screen" }).click();
  await page.getByTestId("viewer-mark").click();
  const marks = page.getByRole("dialog", { name: "Marks" });
  await expect(marks).toBeVisible();
  await expect(marks.getByTestId("marks-play")).toBeEnabled({ timeout: 10_000 });
  return marks;
}

test("captions start off, follow the chosen track at the play head, and stay chosen for that video", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const asked = mediaRequests(page);
  await open(page);
  const { id, tile } = await subtitled(page);
  await standAt(tile, 1);
  // Off by default: these videos burn their captions in.
  await expect(tile.getByRole("button", { name: "Captions off" })).toBeVisible();
  await expect(tile.getByTestId("captions")).toHaveCount(0);
  await tile.getByRole("button", { name: "Captions off" }).click();
  await expect(page.getByRole("menuitemradio", { name: "Off" })).toHaveAttribute("aria-checked", "true");
  await page.getByRole("menuitemradio", { name: "Narration" }).click();
  await expect(tile.getByRole("button", { name: "Captions, Narration" })).toBeVisible();
  await expect(tile.getByTestId("captions")).toHaveText("One. Most people who hate them never drove one.");
  // Two lines; then a gap between cues shows nothing.
  await standAt(tile, 4);
  await expect(tile.getByTestId("captions")).toHaveText("Two. Scroll the comments\non any post.");
  await standAt(tile, 6);
  await expect(tile.getByTestId("captions")).toHaveCount(0);
  // Escaped text reads as the agent wrote it.
  await standAt(tile, 13);
  await expect(tile.getByTestId("captions")).toHaveText("Four & more <3");
  // The other track.
  await tile.getByRole("button", { name: "Captions, Narration" }).click();
  await page.getByRole("menuitemradio", { name: "On-screen text · EN" }).click();
  await standAt(tile, 10);
  await expect(tile.getByTestId("captions")).toHaveText("Link in bio");
  const tracks = asked.filter((blob) => blob !== id).length;
  expect(tracks).toBe(2);

  // Kept across a reload, and the track too: nothing is asked for again but the video.
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await standAt(tile, 10);
  await expect(tile.getByRole("button", { name: "Captions, On-screen text · EN" })).toBeVisible();
  await expect(tile.getByTestId("captions")).toHaveText("Link in bio");
  expect(asked.filter((blob) => blob !== id).length).toBe(tracks);
  // Off again.
  await tile.getByRole("button", { name: "Captions, On-screen text · EN" }).click();
  await page.getByRole("menuitemradio", { name: "Off" }).click();
  await expect(tile.getByTestId("captions")).toHaveCount(0);
  expect(await page.evaluate(() => localStorage.getItem("muxscope.captionChoices"))).toBe("{}");
  expect(errors).toEqual([]);
});

type Sent = { marks: Record<string, unknown>[]; attachments: { kind: string; marks?: number[] }[] };

test("in Marks, suggests changes cue by cue, each with its frame, a spoken note on one, and sends them as Muxscope takes them", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open(page, "#/topic/t4", { transcription: true });
  await fetch(`${MOCK}/heard?text=${encodeURIComponent("the red car shot")}`);
  const { id, tile } = await subtitled(page);
  const marks = await editor(page, tile);
  const panel = marks.getByRole("region", { name: "Cues" });
  // The narration's cues first, each with its number, a frame at its start, its times, and words.
  await expect(panel.getByRole("radio", { name: "Narration" })).toHaveAttribute("aria-checked", "true");
  await expect(panel.getByTestId("cue-2")).toContainText("0:03.0–0:05.4");
  await expect(panel.getByTestId("cue-2")).toContainText("Two. Scroll the comments");
  await expect(panel.getByTestId("cue-1").locator(".cue__frame img")).toHaveAttribute("src", /^data:image\/jpeg/);
  await expect(panel.locator(".cue__frame img")).toHaveCount(4);
  // The Cues tool hides and shows them.
  await marks.getByTestId("marks-cues-toggle").click();
  await expect(panel).toHaveCount(0);
  await marks.getByTestId("marks-cues-toggle").click();
  await expect(panel).toBeVisible();
  // A tap goes to the cue.
  await panel.getByTestId("cue-3").getByRole("button", { name: /Go to cue 3/ }).click();
  await expect(marks.getByTestId("marks-time")).toHaveText(/^0:08\.[12]$/);
  // Captions in Marks: off until chosen, then the frame's cue.
  await marks.getByRole("button", { name: "Captions off" }).click();
  await page.getByRole("menuitemradio", { name: "Narration" }).click();
  await expect(marks.getByTestId("captions")).toHaveText("Three. Most people never even drove one.");
  // On the picture, not the black around it.
  const [words, picture] = await Promise.all([marks.getByTestId("captions").boundingBox(), marks.locator(".mark-stage__content").boundingBox()]);
  expect(words!.y + words!.height).toBeLessThanOrEqual(picture!.y + picture!.height + 1);
  expect(words!.y).toBeGreaterThanOrEqual(picture!.y - 1);

  const menu = async (cue: number, item: string) => {
    await panel.getByRole("button", { name: `Suggest a change to cue ${cue}` }).click();
    await page.getByRole("menuitem", { name: item, exact: true }).click();
  };
  // Change cue 1: pre-filled, its rough length beside its own, amber once it won't fit.
  await menu(1, "Change");
  let sheet = page.getByRole("dialog", { name: "Change cue 1" });
  await expect(sheet.getByTestId("cue-current")).toHaveText("One. Most people who hate them never drove one.");
  await expect(sheet.getByTestId("cue-text")).toHaveValue("One. Most people who hate them never drove one.");
  await expect(sheet.getByTestId("cue-length")).toHaveText("≈ 2.5 s / 2.5 s");
  await sheet.getByTestId("cue-text").fill("One. Most people who hate them have never driven one, not even once, ever.");
  await expect(sheet.getByTestId("cue-length")).toHaveText("≈ 3.9 s / 2.5 s · longer than the cue");
  await expect(sheet.getByTestId("cue-length")).toHaveClass(/is-long/);
  await sheet.getByTestId("cue-text").fill("One. Most never drove one.");
  await expect(sheet.getByTestId("cue-length")).toHaveText("≈ 1.4 s / 2.5 s");
  await expect(sheet.getByTestId("cue-length")).not.toHaveClass(/is-long/);
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-1").locator("s")).toHaveText("One. Most people who hate them never drove one.");
  await expect(panel.getByTestId("cue-1")).toContainText("One. Most never drove one.");
  await expect(marks.getByTestId("mark-row-1")).toBeVisible();
  // Selected, it keeps its cue's own times: no In Here or Out Here.
  await expect(marks.getByTestId("mark-row-1")).toHaveClass(/is-selected/);
  await expect(marks.getByRole("button", { name: "In Here" })).toHaveCount(0);

  // Changed back to its own words: no mark.
  await menu(1, "Change");
  sheet = page.getByRole("dialog", { name: "Change cue 1" });
  await sheet.getByTestId("cue-text").fill(" One. Most people who hate them never drove one. ");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-1").locator("s")).toHaveCount(0);
  await expect(marks.getByTestId("mark-row-1")).toHaveCount(0);
  await menu(1, "Change");
  sheet = page.getByRole("dialog", { name: "Change cue 1" });
  await sheet.getByTestId("cue-text").fill("One. Most never drove one.");
  await sheet.getByRole("button", { name: "Done" }).click();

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
  await sheet.getByTestId("cue-text").fill("Link in bio.");
  await expect(sheet.getByTestId("cue-length")).toHaveText(/^≈ \d\.\d s$/);
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-add-3")).toContainText("New cue at 0:10.9");

  // At the play head on the other track: from cue 2's start.
  await panel.getByTestId("cue-2").getByRole("button", { name: /Go to cue 2/ }).click();
  await expect(marks.getByTestId("marks-time")).toHaveText(/^0:0(2\.9|3\.0)$/);
  await panel.getByRole("radio", { name: "On-screen text · EN" }).click();
  await expect(panel.getByTestId("cue-2")).toContainText("Link in bio");
  await menu(1, "Add at play head");
  sheet = page.getByRole("dialog", { name: /^New cue at 0:0(2\.9|3\.0)$/ });
  await sheet.getByTestId("cue-text").fill("Free shipping");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(panel.getByTestId("cue-add-4")).toContainText("Free shipping");

  // A note alone needs words, typed or spoken: this one is spoken from its mark's note.
  await menu(2, "Note");
  sheet = page.getByRole("dialog", { name: "Note on cue 2" });
  await expect(sheet.getByTestId("cue-text")).toHaveCount(0);
  await sheet.getByTestId("cue-note").fill("bigger");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(marks.getByTestId("mark-row-5")).toHaveClass(/is-selected/);
  const mic = marks.getByTestId("mark-mic");
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.waitForTimeout(1500);
  await page.mouse.up();
  await expect(marks.getByTestId("mark-row-5")).toContainText("Spoken");

  // Sent: cue marks after nothing else, numbered as made, with no pictures.
  await marks.getByTestId("marks-send").click();
  await marks.getByTestId("marks-send-confirm").click();
  await expect(marks).toBeHidden({ timeout: 15_000 });
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  const narration = sent.marks[0].track;
  const onscreen = sent.marks[3].track;
  expect(narration).not.toBe(onscreen);
  const at = sent.marks[3].at_ms as number;
  expect(Math.abs(at - 3000)).toBeLessThan(50);
  expect(sent.marks).toEqual([
    { number: 1, blob: id, note: "", start_ms: 0, end_ms: 2500, track: narration, cue: 1, cue_edit: "change", suggest: "One. Most never drove one." },
    { number: 2, blob: id, note: "too much", start_ms: 3000, end_ms: 5400, track: narration, cue: 2, cue_edit: "remove" },
    { number: 3, blob: id, note: "", at_ms: 10900, track: narration, cue: 3, cue_edit: "add", suggest: "Link in bio." },
    { number: 4, blob: id, note: "", at_ms: at, track: onscreen, cue: 1, cue_edit: "add", suggest: "Free shipping" },
    { number: 5, blob: id, note: "bigger", start_ms: 9000, end_ms: 12000, track: onscreen, cue: 2 },
  ]);
  expect(sent.attachments.map((a) => [a.kind, a.marks])).toEqual([["voice", [5]]]);

  // Under the owner's message, each reads as what it does, with the cue's words.
  if (await page.getByRole("dialog", { name: "Photos and videos" }).isVisible()) await page.keyboard.press("Escape");
  const reply = page.getByRole("main", { name: "Checkout copy" }).locator(".marked").last();
  await expect(reply).toContainText("Change narration cue 1 · Narration");
  await expect(reply).toContainText("“One. Most people who hate them never drove one.” → “One. Most never drove one.”");
  await expect(reply).toContainText("New on-screen text cue after 1");
  expect(errors).toEqual([]);
});

test("a cue mark Muxscope would refuse is caught before it goes", async ({ page }) => {
  await open(page);
  const { tile } = await subtitled(page);
  const marks = await editor(page, tile);
  const panel = marks.getByRole("region", { name: "Cues" });
  await panel.getByRole("button", { name: "Suggest a change to cue 1" }).click();
  await page.getByRole("menuitem", { name: "Change", exact: true }).click();
  const sheet = page.getByRole("dialog", { name: "Change cue 1" });
  await sheet.getByTestId("cue-text").fill(["1", "2", "3", "4", "5", "6", "7", "8", "9"].join("\n"));
  await sheet.getByRole("button", { name: "Done" }).click();
  await marks.getByTestId("marks-send").click();
  await marks.getByTestId("marks-send-confirm").click();
  await expect(marks.getByRole("alert")).toHaveText("Mark 1's wording is more than 8 lines.");
  expect(((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(0);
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
