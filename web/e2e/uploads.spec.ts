// The owner's videos and large files upload in pieces before their message, which then
// shows them as Vendetta keeps them (docs/app-protocol.md "Uploads").
import { readFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const clip = readFileSync(new URL("../mock/fixtures/clip.mp4", import.meta.url));
/** Where screenshots go: E2E_SHOTS, else the test results. */
const shots = process.env.E2E_SHOTS ?? "test-results";

type Log = { starts: { upload: string; kind: string; size: number }[]; chunks: { upload: string; offset: number; bytes: number }[]; cancels: string[]; held: Record<string, { received: number; complete: boolean }> };
const uploads = async (query = ""): Promise<Log> => (await fetch(`${MOCK}/uploads${query ? `?${query}` : ""}`)).json();
const library = (page: Page) => page.locator("input[type=file][accept='image/*,video/*']:not([capture])");
const files = (page: Page) => page.locator("input[type=file][multiple]:not([accept])");
const mine = (page: Page) => page.locator(".message--owner").last();

async function attachClip(page: Page) {
  await library(page).setInputFiles({ name: "clip.mp4", mimeType: "video/mp4", buffer: clip });
  await expect(page.locator(".tray__item")).toContainText("clip.mp4");
  await page.getByRole("button", { name: "Send", exact: true }).click();
}

/** Nothing was sent again from the start: the first piece went once. A late piece at an old offset adds nothing. */
function inOrder(log: Log, upload: string) {
  const offsets = log.chunks.filter((c) => c.upload === upload).map((c) => c.offset);
  expect(offsets.filter((o) => o === 0)).toHaveLength(1);
  expect(log.held[upload]?.complete ?? true).toBe(true);
}

test("a picked MP4 uploads with its progress, then shows as a video that plays and can be marked", async ({ page }) => {
  await open(page, "#/topic/t5", {}, { upload_chunk: 250 });
  await uploads("chunk=8192");
  await attachClip(page);
  const bar = mine(page).getByRole("progressbar", { name: "Uploading" });
  await expect(bar).toBeVisible();
  await expect(mine(page).locator(".video-tile--local video")).toBeVisible();
  await expect.poll(async () => Number(await bar.getAttribute("aria-valuenow"))).toBeGreaterThan(20);
  await mine(page).screenshot({ path: `${shots}/upload-progress.png` });
  // Once whole, the message goes naming the upload, and Vendetta's copy replaces this browser's.
  const tile = mine(page).locator('.video-tile[data-blob^="m-"]');
  await expect(tile).toBeVisible({ timeout: 15_000 });
  await expect(bar).toHaveCount(0);
  const log = await uploads();
  expect(log.starts).toHaveLength(1);
  expect(log.starts[0]).toMatchObject({ kind: "video", size: clip.length });
  inOrder(log, log.starts[0].upload);
  // Accepted: the upload is no longer needed.
  await expect.poll(async () => (await uploads()).cancels).toEqual([log.starts[0].upload]);
  // It plays from Vendetta's media URL, as an agent's video does.
  await tile.getByRole("button", { name: /^Video/ }).click();
  await expect.poll(() => tile.locator("video").evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0.2);
  const blob = await tile.getAttribute("data-blob");
  expect(((await (await fetch(`${MOCK}/media-asks`)).json()) as Record<string, number>)[blob!]).toBeGreaterThan(0);
  await mine(page).screenshot({ path: `${shots}/upload-sent.png` });
  await mine(page).locator(".message__stack").click({ button: "right", position: { x: 8, y: 8 } });
  await expect(page.getByRole("menuitem", { name: "Mark" })).toBeVisible();
});

test("an upload whose connection drops resumes from what Vendetta holds", async ({ page }) => {
  await open(page, "#/topic/t5", {}, { upload_chunk: 200 });
  await uploads("chunk=8192");
  await attachClip(page);
  const bar = mine(page).getByRole("progressbar", { name: "Uploading" });
  await expect.poll(async () => Number(await bar.getAttribute("aria-valuenow"))).toBeGreaterThan(20);
  // The next piece closes the connection unread.
  await fetch(`${MOCK}/drop?request=upload_chunk`);
  await expect(mine(page).locator('.video-tile[data-blob^="m-"]')).toBeVisible({ timeout: 20_000 });
  const log = await uploads();
  const id = log.starts[0].upload;
  expect(log.starts.filter((s) => s.upload === id).length).toBeGreaterThanOrEqual(2);
  inOrder(log, id);
  await expect(mine(page).getByLabel("Delivered")).toBeVisible();
});

test("an upload Vendetta refuses tries once more from the start, then fails with why and goes with Send again", async ({ page }) => {
  await open(page, "#/topic/t5");
  await uploads("refuse=This video is not H.264");
  await attachClip(page);
  const failed = mine(page).locator(".failed-mark");
  await expect(failed).toContainText("This video is not H.264");
  const log = await uploads();
  expect(log.starts).toHaveLength(2);
  await uploads("clear");
  await failed.click();
  await expect(mine(page).locator('.video-tile[data-blob^="m-"]')).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(".message--owner .failed-mark")).toHaveCount(0);
});

test("a stopped upload waits unsent, and Send again goes on from where it stopped", async ({ page }) => {
  await open(page, "#/topic/t5", {}, { upload_chunk: 300 });
  await uploads("chunk=8192");
  await attachClip(page);
  const bar = mine(page).getByRole("progressbar", { name: "Uploading" });
  await expect.poll(async () => Number(await bar.getAttribute("aria-valuenow"))).toBeGreaterThan(10);
  await mine(page).getByRole("button", { name: "Stop upload" }).click();
  const failed = mine(page).locator(".failed-mark");
  await expect(failed).toContainText("Upload stopped");
  const before = await uploads();
  const id = before.starts[0].upload;
  expect(before.held[id].received).toBeGreaterThan(0);
  await fetch(`${MOCK}/delay?request=upload_chunk&ms=0`);
  await failed.click();
  await expect(mine(page).locator('.video-tile[data-blob^="m-"]')).toBeVisible({ timeout: 15_000 });
  const after = await uploads();
  expect(after.starts.filter((s) => s.upload === id)).toHaveLength(2);
  inOrder(after, id);
});

test("a file over 20 MB uploads first and is saved from Vendetta's copy", async ({ page }) => {
  await open(page, "#/topic/t5");
  await files(page).setInputFiles({ name: "big.zip", mimeType: "application/zip", buffer: Buffer.alloc(21 * 1024 * 1024, 7) });
  await expect(page.locator(".tray__item")).toContainText("big.zip");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  const row = mine(page).locator(".document");
  await expect(row).toContainText("big.zip");
  await expect(mine(page).getByLabel("Delivered")).toBeVisible({ timeout: 20_000 });
  const log = await uploads();
  expect(log.starts[0]).toMatchObject({ kind: "document", size: 21 * 1024 * 1024 });
  const download = page.waitForEvent("download");
  await row.getByRole("button", { name: "Download big.zip" }).click();
  expect((await download).suggestedFilename()).toBe("big.zip");
});

test("seven videos go in one message, each uploaded before it", async ({ page }) => {
  await open(page, "#/topic/t5");
  await library(page).setInputFiles(Array.from({ length: 7 }, (_, i) => ({ name: `clip${i}.mp4`, mimeType: "video/mp4", buffer: clip })));
  await expect(page.locator(".tray__item")).toHaveCount(7);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(mine(page).locator('.video-tile[data-blob^="m-"]')).toHaveCount(7, { timeout: 30_000 });
  const log = await uploads();
  expect(log.starts).toHaveLength(7);
  await expect.poll(async () => (await uploads()).cancels).toHaveLength(7);
});
