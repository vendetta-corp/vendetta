// Voice mode's turn-taking in Chrome, with a recording played as the microphone:
// Silero VAD on the page hears speech over noise and sends the note under a
// second and a half after the last word, and noise alone sends nothing.
import { readFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { open, sentFrames, test } from "./helpers";

/** Plays `name` (from src/test/audio) as the microphone, starting `delay` ms after the page asks for it. */
async function microphone(page: Page, name: string, delay = 4000) {
  const audio = readFileSync(new URL(`../src/test/audio/${name}`, import.meta.url));
  await page.route("**/__mic.wav", (route) => route.fulfill({ body: audio, contentType: "audio/wav" }));
  await page.addInitScript((delay) => {
    const state = window as unknown as { micStartedAt?: number; micEndedAt?: number };
    navigator.mediaDevices.getUserMedia = async () => {
      const context = new AudioContext();
      const buffer = await context.decodeAudioData(await (await fetch("/__mic.wav")).arrayBuffer());
      const destination = context.createMediaStreamDestination();
      setTimeout(() => {
        const source = context.createBufferSource();
        source.buffer = buffer;
        source.connect(destination);
        source.onended = () => (state.micEndedAt = Date.now());
        source.start();
        state.micStartedAt = Date.now();
      }, delay);
      return destination.stream;
    };
  }, delay);
}

/** The voice notes the page sends, with when. */
function voiceSends(page: Page) {
  const sends = sentFrames(page, ["send"]);
  const at: number[] = [];
  page.on("websocket", (ws) => ws.on("framesent", ({ payload }) => String(payload).includes('"kind":"voice"') && at.push(Date.now())));
  return { voice: () => sends.filter((f) => (f.attachments as { kind: string }[] | undefined)?.some((a) => a.kind === "voice")), at };
}

test("sends what was said over noise soon after the last word, without the noise before it", async ({ page }) => {
  test.setTimeout(60_000);
  await microphone(page, "speech-in-noise.wav");
  const sends = voiceSends(page);
  await open(page, "#/tasks");
  await page.getByRole("button", { name: "Talk to Master" }).click();
  await expect.poll(() => sends.voice().length, { timeout: 20_000 }).toBe(1);
  const started = await page.evaluate(() => (window as unknown as { micStartedAt: number }).micStartedAt);
  // Speech ends 5.46 s into the recording.
  const after = (sends.at[0] - started) / 1000 - 5.46;
  console.log(`voice note sent ${after.toFixed(2)} s after the last word`);
  expect(after).toBeGreaterThan(0.4);
  expect(after).toBeLessThan(1.6);
  // The 3.4 s of speech, not the 2 s of noise before it: the note runs from just before the first word.
  const duration = (sends.voice()[0].attachments as { duration: number }[])[0].duration;
  expect(duration).toBeGreaterThanOrEqual(3);
  expect(duration).toBeLessThanOrEqual(5);
  await page.getByRole("button", { name: "End voice mode" }).click();
});

test("noise alone sends nothing", async ({ page }) => {
  test.setTimeout(60_000);
  await microphone(page, "noise.wav", 1000);
  const sends = voiceSends(page);
  await open(page, "#/tasks");
  await page.getByRole("button", { name: "Talk to Master" }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { micEndedAt?: number }).micEndedAt), { timeout: 30_000 }).toBeGreaterThan(0);
  // A turn would have ended by now, had the noise started one.
  // sleep-ok: a turn's end timer, in which noise must start no turn.
  await page.waitForTimeout(Number(process.env.VENDETTA_TEST_VOICE_END_MS) || 1500);
  expect(sends.voice()).toEqual([]);
  await expect(page.locator(".voice-panel")).toContainText("Speak now");
  await page.getByRole("button", { name: "End voice mode" }).click();
});
