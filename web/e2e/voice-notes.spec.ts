// The web client against the mock endpoint: voice notes, recording, and the voice limit.
import { type Page, expect } from "@playwright/test";
import { MOCK, frames, open, row, holdToRecord, online, test } from "./helpers";

test("plays a voice note and shows its transcription", async ({ page }) => {
  await open(page, "#/topic/t4");
  const note = page.locator(".message--owner .audio");
  await expect(page.locator(".transcript")).toContainText("shorter and friendlier");
  await note.getByRole("button", { name: "Play" }).click();
  await expect(note.getByRole("button", { name: "Pause" })).toBeVisible();
});

test("records a voice note by holding, and gets its transcription", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  // Starting the recorder (microphone, MediaRecorder) is slow on a loaded host.
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(".lock-hint")).toBeVisible();
  // A second of audio.
  await expect(page.getByRole("status", { name: "Recording" }).locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await page.mouse.up();
  const sent = page.locator(".message--owner .audio");
  await expect(sent).toBeVisible();
  await expect(page.locator(".message--owner .transcript")).toContainText("transcribed");
});

test("sends a voice note to a chat from the list without opening it", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("status", { name: "Recording" })).toBeVisible();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(dialog).toHaveCount(0);
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await expect(dialog.locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await dialog.getByRole("button", { name: "Send" }).click();
  await expect(page.getByText("Voice note sent to Checkout copy")).toBeVisible();
  expect(page.url()).not.toContain("#/topic/");
  await row(page, "Checkout copy").click();
  const sent = page.locator(".message--owner").last();
  await expect(sent.locator(".audio")).toBeVisible();
  await expect(sent.locator(".transcript")).toContainText("transcribed");
});

test("locks a recording by sliding up, then sends it", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible({ timeout: 30_000 });
  await page.mouse.move(x, y - 40, { steps: 5 });
  await page.mouse.move(x, y - 90, { steps: 5 });
  await page.mouse.up();
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await expect(page.getByRole("status", { name: "Recording" }).locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await page.getByRole("button", { name: "Send voice message" }).click();
  await expect(page.locator(".message--owner .audio")).toBeVisible();
});

test("a tap on the microphone explains how to record", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.getByRole("button", { name: "Record a voice message" }).click();
  await expect(page.locator(".toast")).toHaveText("Hold to record. Slide up to lock.");
});

test("a voice note Vendetta refuses waits in the chat, across a reload, until Retry sends it", async ({ page }) => {
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/fail?request=send&message=${encodeURIComponent("Voice notes must be at most 5 minutes")}`);
  await holdToRecord(page);
  const failed = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(failed.locator(".failed-mark")).toContainText("Voice notes must be at most 5 minutes");
  await fetch(`${MOCK}/fail?request=send&clear`);
  // The page closing loses nothing: the note and its audio are still here to send.
  await page.reload();
  await online(page);
  await expect(failed).toHaveCount(1);
  await expect(failed.locator(".audio")).toBeVisible();
  await failed.locator(".failed-mark").click();
  await expect(failed.locator(".transcript")).toContainText("transcribed");
  await expect(failed).toHaveCount(1);
  await expect(page.locator(".failed-mark")).toHaveCount(0);
});

test("a voice note whose connection drops before Vendetta confirms it reads unconfirmed, and Retry sends it once", async ({ page }) => {
  await open(page, "#/topic/t5");
  // Unanswered on this connection and once more on the next.
  await fetch(`${MOCK}/drop?request=send&times=2`);
  await holdToRecord(page);
  const note = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  // The next connection's missed events do not have it, so it never arrived.
  await expect(note.locator(".failed-mark")).toContainText("Not confirmed", { timeout: 15_000 });
  await note.locator(".audio").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Discard" })).toBeVisible();
  await page.keyboard.press("Escape");
  // Vendetta may have it: the mark asks first.
  await note.locator(".failed-mark").click();
  await page.getByRole("dialog", { name: "Send this again?" }).getByRole("button", { name: "Send Again" }).click();
  await expect(note.locator(".transcript")).toContainText("transcribed");
  await expect(note).toHaveCount(1);
});

// MARK: The voice limit

/** Voice notes the mock has received: their format and a hash of their audio. */
const voicesSent = async (): Promise<{ mime: string; size: number; head: string; hash: string; duration?: number }[]> => (await fetch(`${MOCK}/voices`)).json();

/** Opens the app with the server saying these about voice, as `voice_max_seconds` and `transcription`. */
async function openSaying(page: Page, route: string, features: { voice_max_seconds?: number; transcription?: boolean }) {
  await open(page, route);
  const query = Object.entries(features).map(([k, v]) => `${k}=${v}`).join("&");
  await fetch(`${MOCK}/features?${query}`);
  await page.reload();
  await online(page);
}

test("shows the time left in a recording's last minute, and sends it when the limit is reached", async ({ page }) => {
  // A tiny limit from Vendetta, so the test reaches it in seconds.
  await openSaying(page, "#/topic/t5", { voice_max_seconds: 8 });
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  // From the keyboard it records hands-free, until the limit.
  await page.keyboard.press("Enter");
  const bar = page.getByRole("status", { name: "Recording" });
  const left = bar.getByRole("timer");
  await expect(left).toHaveText(/^0:0[5-8] left$/);
  await expect(left).toHaveAccessibleName(/^\d seconds? left$/);
  await expect(left).toHaveText(/^0:0[0-3] left$/, { timeout: 8000 });
  // At the limit it stops and sends what was said.
  await expect(bar).toHaveCount(0, { timeout: 5000 });
  const sent = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(sent.locator(".transcript")).toContainText("transcribed");
  const [voice] = await voicesSent();
  // Compressed by default: WebM's EBML header, far under WAV's 32 KB a second.
  expect(voice).toMatchObject({ mime: "audio/webm", head: "1a45dfa3" });
  expect(voice.duration).toBeGreaterThanOrEqual(7);
  expect(voice.duration).toBeLessThanOrEqual(9);
  expect(voice.size).toBeGreaterThan(0);
  expect(voice.size).toBeLessThan(9 * 16_000);
});

test("a voice note from the list stops and sends at the limit, with the time left before it", async ({ page }) => {
  await openSaying(page, "#/", { voice_max_seconds: 8 });
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("timer")).toBeVisible();
  await expect(page.getByText("Voice note sent to Checkout copy")).toBeVisible({ timeout: 12_000 });
  await expect(dialog).toHaveCount(0);
  // The toast shows as the note is staged; the upload follows the checked send.
  await expect.poll(async () => (await voicesSent()).length).toBe(1);
});

test("no time left shows until the last minute of the limit", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await expect(page.getByRole("status", { name: "Recording" }).locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await expect(page.getByRole("status", { name: "Recording" }).getByRole("timer")).toHaveCount(0);
  await page.getByRole("button", { name: "Delete recording" }).click();
});

test("keeps the voice limit Vendetta last said in this browser", async ({ page }) => {
  await open(page, "#/topic/t5");
  const saved = () => page.evaluate(() => localStorage.getItem("vendetta.voiceMaxSeconds"));
  await expect.poll(saved).toBe("900");
  await fetch(`${MOCK}/features?voice_max_seconds=120`);
  await page.reload();
  await online(page);
  await expect.poll(saved).toBe("120");
  // Two minutes: the time left shows from the start of the last one.
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await expect(page.getByRole("status", { name: "Recording" }).getByRole("timer")).toHaveCount(0);
  await page.getByRole("button", { name: "Delete recording" }).click();
});

test("offers no voice while Vendetta has no transcription", async ({ page }) => {
  await openSaying(page, "#/topic/t5", { transcription: false });
  await expect(page.getByRole("button", { name: "Record a voice message" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Talk to Master" })).toHaveCount(0);
  const chat = page.getByRole("main", { name: "Product photos" });
  await expect(chat.getByRole("button", { name: "Voice mode" })).toHaveCount(0);
  await expect(chat.locator(".modes").getByRole("button", { name: /Voice/ })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Voice note to / })).toHaveCount(0);
  await row(page, "Checkout copy").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Send voice note" })).toHaveCount(0);
  await expect(page.getByRole("menuitem", { name: "Voice mode" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(page.locator(".sidebar__head").getByRole("button", { name: "Talk to Master" })).toHaveCount(0);
  // Typing still sends.
  await page.getByLabel("Message", { exact: true }).fill("Typed instead");
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeEnabled();
  await page.getByLabel("Message", { exact: true }).fill("");
  // Once it has transcription again, voice is back.
  await fetch(`${MOCK}/features?transcription=true`);
  await page.reload();
  await expect(page.getByRole("button", { name: "Record a voice message" })).toBeVisible();
});

test("records WAV where this browser asks for it, the fallback where nothing compressed records", async ({ page }) => {
  await open(page, "#/topic/t5", { voiceFormat: JSON.stringify("wav") });
  await holdToRecord(page, 1500);
  const sent = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(sent.locator(".transcript")).toContainText("transcribed");
  const [voice] = await voicesSent();
  // 16 kHz 16-bit mono: about 32 KB a second.
  expect(voice).toMatchObject({ mime: "audio/wav", head: "52494646" });
  expect(voice.size).toBeGreaterThan(1.2 * 30_000);
  expect(voice.size).toBeLessThan(2.5 * 34_000);
});

test("a voice note Vendetta rejects keeps its audio in this browser, and Retry after a reload sends the same audio", async ({ page }) => {
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/fail?request=voice&message=transcription`);
  await holdToRecord(page);
  const notes = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(notes.first().locator(".failed-mark")).toBeVisible();
  await fetch(`${MOCK}/fail?request=voice&clear`);
  // Kept until Vendetta accepts it, across a reload.
  const kept = () => page.evaluate(async () => {
    const open = indexedDB.open("vendetta-state");
    const db: IDBDatabase = await new Promise((resolve) => (open.onsuccess = () => resolve(open.result)));
    const read = db.transaction("kv").objectStore("kv").get("keptVoice");
    return new Promise<{ blobs: string[] }[]>((resolve) => (read.onsuccess = () => resolve(read.result ?? [])));
  });
  await expect.poll(async () => (await kept()).length).toBe(1);
  await page.reload();
  await online(page);
  await notes.first().locator(".failed-mark").click();
  await expect(notes).toHaveCount(2);
  await expect(notes.last().locator(".transcript")).toContainText("transcribed");
  const [first, again] = await voicesSent();
  expect(again.hash).toBe(first.hash);
  // The resend was accepted; the rejected one stays kept for another try.
  await expect.poll(async () => (await kept()).length).toBe(1);
});

test("leaving a chat while recording keeps the voice note there unsent", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  // From the keyboard it records hands-free.
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await expect(page.getByRole("status", { name: "Recording" }).locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await row(page, "Checkout copy").click();
  await expect(page.locator(".toast")).toHaveText("The voice note waits unsent in Product photos");
  await row(page, "Product photos").click();
  const kept = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(kept.locator(".failed-mark")).toContainText("Not sent: the chat closed while recording");
  await kept.locator(".failed-mark").click();
  await expect(kept.locator(".transcript")).toContainText("transcribed");
});

test("a voice note from the list closed without Send or Delete waits unsent in its chat", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await expect(dialog.locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".toast")).toHaveText("The voice note waits unsent in Checkout copy");
  await row(page, "Checkout copy").click();
  await expect(page.locator(".message--owner").last().locator(".failed-mark")).toContainText("Not sent: the voice note was closed");
});

/** A microphone that takes a moment to start, as a real one does, before all on its first use. */
async function slowMicrophone(page: Page, ms = 700) {
  await page.addInitScript((ms) => {
    const open = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
    // sleep-ok: a stand-in microphone slow to open, the case under test.
    navigator.mediaDevices.getUserMedia = (constraints) => new Promise((resolve) => setTimeout(resolve, ms)).then(() => open(constraints));
  }, ms);
}

/** Presses the microphone, slides straight up past the lock, rests there, and lets go: by touch or with the mouse. */
async function slideUpToLock(page: Page, by: "touch" | "mouse") {
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  const cdp = by === "touch" ? await page.context().newCDPSession(page) : undefined;
  const at = async (type: "touchStart" | "touchMove" | "touchEnd", to: number) => cdp!.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y: to }] });
  if (cdp) await at("touchStart", y);
  else {
    await page.mouse.move(x, y);
    await page.mouse.down();
  }
  for (let step = 1; step <= 10; step++) {
    if (cdp) await at("touchMove", y - step * 10);
    else await page.mouse.move(x, y - step * 10);
    await frames(page);
  }
  // Resting at the top: no more moves arrive while the microphone finishes starting.
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible({ timeout: 30_000 });
  if (cdp) await at("touchEnd", y - 100);
  else await page.mouse.up();
}

test.describe("on a phone", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("a slide up locks while the microphone is still starting, and the send arrow sends", async ({ page }) => {
    await slowMicrophone(page);
    await fetch(`${MOCK}/reset`);
    await page.goto("/");
    await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
    await page.goto("/#/topic/t5");
    await page.reload();
    await slideUpToLock(page, "touch");
    // Locked: still recording, hands-free, after the finger lifted.
    // Starting the recorder (microphone, MediaRecorder) is slow on a loaded host.
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
    // Still recording once the finger is off.
    await expect(page.getByRole("status", { name: "Recording" }).locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
    await page.getByRole("button", { name: "Send voice message" }).tap();
    await expect(page.locator(".message--owner .audio")).toBeVisible();
    await expect(page.getByRole("status", { name: "Recording" })).toHaveCount(0);
  });
});

test("with the mouse, a slide up locks while the microphone is still starting, and the send arrow sends", async ({ page }) => {
  await slowMicrophone(page);
  await open(page, "#/topic/t5");
  await slideUpToLock(page, "mouse");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  // Still recording once the button is let go.
  await expect(page.getByRole("status", { name: "Recording" }).locator(".recording__time")).toHaveText(/^0:0[2-9]$/);
  await page.getByRole("button", { name: "Send voice message" }).click();
  await expect(page.locator(".message--owner .audio")).toBeVisible();
});
