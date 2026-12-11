// The web client against the mock endpoint: audio files and a video's cue marks, which need a
// browser's media. The projects view: src/ui/projects-view.test.tsx.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

test("plays an agent's audio file from its streamed URL, named, and a spoken reply as before", async ({ page }) => {
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const soft = chat.getByRole("group", { name: "Audio chime-1.wav" });
  await expect(soft).toContainText("chime-1.wav");
  await expect(soft).toContainText("0:20");
  // The link's text shows under it; a link named for the file adds nothing.
  await expect(chat.locator(".content", { has: page.getByRole("group", { name: "Audio chime-1.wav" }) })).toContainText("soft");
  await expect(chat.locator(".content", { has: page.getByRole("group", { name: "Audio chime-2.wav" }) }).locator("p.plain")).toHaveCount(0);
  await expect(chat.getByRole("group", { name: "Audio chime-2.wav" })).toBeVisible();
  // Nothing is asked before Play; then a grant, and the player streams ranges of it.
  expect(frames.filter((f) => f.type === "media")).toHaveLength(0);
  await soft.getByRole("button", { name: "Play" }).click();
  const player = soft.locator("audio");
  await expect(player).toHaveAttribute("src", /\/media\/[^/]+\/chime-1\.wav$/);
  await expect.poll(() => page.evaluate(() => (document.querySelector(".audio-file audio") as HTMLAudioElement | null)?.currentTime ?? 0)).toBeGreaterThan(0);
  expect(frames.filter((f) => f.type === "media")).toHaveLength(1);
  // A kept copy is never fetched whole over the socket.
  expect(frames.filter((f) => f.type === "fetch" && f.blob?.startsWith("m-"))).toHaveLength(0);
  const ranges: string[] = await (await fetch(`${MOCK}/media-ranges`)).json();
  expect(ranges.length).toBeGreaterThan(0);
  // The spoken reply plays from its fetched blob, as before.
  await expect(chat.locator(".audio").filter({ hasText: /0:0\d|Spoken reply/ }).first()).toBeVisible();
  await chat.locator(".audio .audio__play").last().click();
  await expect.poll(() => page.evaluate(() => (document.querySelector(".audio-file audio") as HTMLAudioElement | null)?.paused)).toBe(true);
  expect(frames.some((f) => f.type === "fetch" && f.blob?.startsWith("b"))).toBe(true);
});

test("lists the owner's suggestions on a video's subtitle cues under the reply, with each cue's words once its track loads", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/marks?topic=t4`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const list = chat.locator(".marked__note");
  await expect(list).toHaveText([
    "1Change narration cue 3 · Narration“Most people never even drove one.” → “Most never drove one.”",
    "2Remove narration cue 1 · Narration“Most people who hate them never drove one.”too much",
    "3New narration cue after 3, at 0:11.5 · Narration“Link in bio.”",
    "4Change on-screen text cue 1 · On-screen text · EN“50% OFF” → “40% OFF”",
    "5Note on narration cue 2 · Narration“Scroll the comments on any post.”different footage under this line",
  ]);
  // Cue marks are words: no picture, and the video is named.
  await expect(chat.locator(".marked__picture")).toHaveCount(0);
  await expect(chat.locator(".marked__media")).toHaveText("Video intro.mp4");
  expect(errors).toEqual([]);
});

test("an audio file that cannot play asks for its URL once more, then says so", async ({ page }) => {
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const row = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Audio broken.wav" });
  await row.getByRole("button", { name: "Play" }).click();
  await expect(row).toContainText("This audio cannot be played");
  // sleep-ok: a window in which no third URL request may follow.
  await page.waitForTimeout(1500);
  expect(frames.filter((f) => f.type === "media").length).toBe(2);
});

test("a clock ahead of the server's asks for an audio URL again no sooner than a minute", async ({ page }) => {
  // The page's clock runs 56 minutes ahead: its URL seems to expire within the hour's last five minutes.
  await page.addInitScript(() => {
    const ahead = 56 * 60_000;
    const now = Date.now.bind(Date);
    Date.now = () => now() + ahead;
  });
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const soft = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Audio chime-1.wav" });
  await soft.getByRole("button", { name: "Play" }).click();
  await expect(soft.locator("audio")).toBeVisible();
  // sleep-ok: a window in which the URL must not be asked for again.
  await page.waitForTimeout(2000);
  expect(frames.filter((f) => f.type === "media").length).toBe(1);
});

