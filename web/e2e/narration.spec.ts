// The web client against the mock endpoint: listening to replies and voice mode.
import { inflateRawSync } from "node:zlib";
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open } from "./helpers";

/** Counts the page's `narrate` requests and lists the narration frames it receives, in order. */
function watchNarration(page: Page) {
  const seen = { sent: 0, received: [] as string[] };
  const parse = (payload: string | Buffer) => {
    try {
      return JSON.parse(typeof payload === "string" ? payload : inflateRawSync(payload).toString());
    } catch {
      return {};
    }
  };
  page.on("websocket", (ws) => {
    ws.on("framesent", ({ payload }) => {
      if (parse(payload).type === "narrate") seen.sent++;
    });
    ws.on("framereceived", ({ payload }) => {
      const frame = parse(payload);
      if (frame.type === "narration_part") seen.received.push(`part ${frame.index}`);
      if (frame.type === "narration_result") seen.received.push(frame.ok ? `done ${frame.parts}` : "failed");
    });
  });
  return seen;
}

/** Keeps every audio element the page plays, in the order each first plays. */
async function recordPlayback(page: Page) {
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play;
    const played: HTMLMediaElement[] = [];
    (window as unknown as { played: HTMLMediaElement[] }).played = played;
    HTMLMediaElement.prototype.play = function () {
      if (!played.includes(this)) played.push(this);
      return play.call(this);
    };
  });
  return () => page.evaluate(() => (window as unknown as { played: HTMLMediaElement[] }).played.map((a) => Math.round(a.duration * 10) / 10));
}

/** The reading's length on the listen bar: the time read plus the time left. */
async function listenLength(page: Page): Promise<number> {
  const times = await page.locator(".listen__scrub .num").allTextContents();
  return times.reduce((sum, time) => {
    const [minutes, seconds] = time.replace("-", "").split(":").map(Number);
    return sum + minutes * 60 + seconds;
  }, 0);
}

/** Whether the listen bar shows the pieces' own 6 seconds, give or take rounding. */
async function settledLength(page: Page): Promise<boolean> {
  const length = await listenLength(page);
  return length >= 5 && length <= 7;
}

test("listens to a reply as its pieces arrive, and replays it from this browser", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await expect(message.getByRole("status", { name: "Preparing to read aloud" })).toBeVisible();
  await expect(page.locator(".listen")).toContainText("Preparing the voice");
  // It plays the first piece while the rest are still coming, showing the server's estimate of the whole reading.
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  expect(narration.received).not.toContain("done 3");
  await expect(page.locator(".listen__scrub")).toBeVisible();
  expect(await listenLength(page)).toBeGreaterThanOrEqual(7);
  // Once all came, the length is the pieces' own, and they play one after another to the end.
  await expect.poll(() => narration.received, { intervals: [100] }).toContain("done 3");
  expect(await settledLength(page)).toBe(true);
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 12_000 });
  expect(narration.received).toEqual(["part 0", "part 1", "part 2", "done 3"]);
  expect(await played()).toEqual([1.5, 2, 2.5]);

  // A replay plays the kept pieces without asking the server, and skips across them.
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  await expect.poll(() => settledLength(page)).toBe(true);
  expect(narration.sent).toBe(1);
  await page.locator(".listen").getByRole("button", { name: "Forward 15 seconds" }).click();
  await expect(page.locator(".listen")).toHaveCount(0);
  expect(await played()).toEqual([1.5, 2, 2.5, 1.5, 2.5]);
});

test("waits for a piece that comes after the one before has ended, then reads on", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4", {}, { narration: 2500 });
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  // The first piece ends well before the second comes; the reading waits for it.
  await expect.poll(() => page.evaluate(() => (window as unknown as { played: HTMLMediaElement[] }).played[0]?.ended), { intervals: [100] }).toBe(true);
  expect(narration.received).toEqual(["part 0"]);
  await expect(page.locator(".listen")).toBeVisible();
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 15_000 });
  expect(narration.received).toEqual(["part 0", "part 1", "part 2", "done 3"]);
  expect(await played()).toEqual([1.5, 2, 2.5]);
});

test("skips no further than the audio that has come, and reads on when the next piece arrives", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4", {}, { narration: 2500 });
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  // From the first piece the bar shows the server's 9-second estimate, not the 1.5 seconds that came.
  await expect(page.locator(".listen__scrub")).toBeVisible();
  const estimate = await listenLength(page);
  expect(estimate).toBeGreaterThanOrEqual(8);
  expect(estimate).toBeLessThanOrEqual(10);
  // Skipping past it waits at its end for the next piece.
  await page.locator(".listen").getByRole("button", { name: "Forward 15 seconds" }).click();
  await expect(page.locator(".listen__scrub .num").first()).toHaveText(/^0:0[12]$/);
  expect(narration.received).toEqual(["part 0"]);
  await expect.poll(() => narration.received).toEqual(["part 0", "part 1"]);
  await expect(page.locator(".listen")).toBeVisible();
  await expect.poll(() => narration.received, { intervals: [100] }).toContain("done 3");
  expect(await settledLength(page)).toBe(true);
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 15_000 });
  expect(await played()).toEqual([1.5, 2, 2.5]);
});

test("finishes reading the pieces that came when the voice service fails partway", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/fail?request=narrate&after=1&message=${encodeURIComponent("The voice service failed")}`);
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await expect(page.locator(".listen__scrub")).toBeVisible();
  // The estimate gives way to the length of the one piece that came.
  await expect(page.locator(".listen__scrub .num").last()).toHaveText(/^-0:0[0-2]$/);
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 8000 });
  expect(narration.received).toEqual(["part 0", "failed"]);
  expect(await played()).toEqual([1.5]);
  // An incomplete reading is not kept: listening again asks the server.
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await expect(page.locator(".listen")).toBeVisible();
  await expect.poll(() => narration.sent).toBe(2);
  await page.locator(".listen").getByRole("button", { name: "Stop" }).click();
  await expect(page.locator(".listen")).toHaveCount(0);
});

test("talks to Master in voice mode from anywhere, and closes it", async ({ page }) => {
  await open(page, "#/tasks");
  await page.getByRole("button", { name: "Talk to Master" }).click();
  const panel = page.getByRole("region", { name: "Voice mode" }).or(page.locator(".voice-panel"));
  await expect(panel).toContainText("Master");
  await expect(panel.locator(".orb")).toBeVisible();
  await panel.getByRole("button", { name: "End voice mode" }).click();
  await expect(page.locator(".voice-panel")).toHaveCount(0);
  // Jump mode reaches it too, by the letter on its button.
  await page.keyboard.press("Alt+g");
  const talk = page.locator(".sidebar__head").getByRole("button", { name: "Talk to Master" });
  await expect(talk).toHaveAttribute("data-jump-label", /^[a-z]{1,2}$/);
  for (const k of (await talk.getAttribute("data-jump-label"))!) await page.keyboard.press(k);
  await expect(page.locator(".voice-panel")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".voice-panel")).toHaveCount(0);
});
