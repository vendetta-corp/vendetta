// Command mode: the open line to the Master, its own screen over the app. Entering
// and leaving tell Vendetta, a reply's agent lines draw as live rows, a row opens
// its agent beside the Master, and Mute keeps what arrives until it is lifted.
import { readFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { MOCK, agentsSent, open, sentFrames, test, watchAlerts } from "./helpers";

/** A microphone that hears nothing, so the line listens and never sends. */
async function silentMicrophone(page: Page) {
  await page.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => new AudioContext().createMediaStreamDestination().stream;
  });
}

/** Plays a recording as the microphone `delay` ms after the page asks for it: the owner speaks once. */
async function speaking(page: Page, delay = 1500) {
  const audio = readFileSync(new URL("../src/test/audio/speech-in-noise.wav", import.meta.url));
  await page.route("**/__mic.wav", (route) => route.fulfill({ body: audio, contentType: "audio/wav" }));
  await page.addInitScript((delay) => {
    navigator.mediaDevices.getUserMedia = async () => {
      const context = new AudioContext();
      const buffer = await context.decodeAudioData(await (await fetch("/__mic.wav")).arrayBuffer());
      const destination = context.createMediaStreamDestination();
      setTimeout(() => {
        const source = context.createBufferSource();
        source.buffer = buffer;
        source.connect(destination);
        source.start();
      }, delay);
      return destination.stream;
    };
  }, delay);
}

const line = (page: Page) => page.getByRole("region", { name: "Command line" });

async function enter(page: Page) {
  await page.locator(".sidebar__head").getByRole("button", { name: "Command" }).click();
  await expect(page).toHaveURL(/#\/command$/);
  await expect(line(page).getByRole("status")).toHaveText("Listening", { timeout: 20_000 });
}

test("the Command entry opens its own screen over the app, tells Vendetta, and End goes back to where the owner was", async ({ page }) => {
  await silentMicrophone(page);
  const frames = sentFrames(page, ["command"]);
  await open(page, "#/topic/t1");
  await enter(page);
  const screen = page.getByRole("main", { name: "Command" });
  await expect(screen.locator(".command-screen__head h1")).toHaveText("Command");
  // The whole screen: no sidebar, and no chat with a composer under the line.
  await expect(page.locator(".sidebar")).toHaveCount(0);
  await expect(page.locator(".composer")).toHaveCount(0);
  const box = await page.locator(".command-screen").boundingBox();
  expect(box).toMatchObject({ x: 0, y: 0, width: page.viewportSize()!.width });
  expect(frames).toEqual([{ type: "command", on: true }]);
  await line(page).getByRole("button", { name: /End/ }).click();
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect(line(page)).toHaveCount(0);
  await expect(page.locator(".sidebar")).toBeVisible();
  expect(frames.at(-1)).toEqual({ type: "command", on: false });
});

test("the latest reply is large at the foot and the earlier ones smaller above it", async ({ page }) => {
  await silentMicrophone(page);
  await open(page, "#/");
  await enter(page);
  await fetch(`${MOCK}/command-feed`);
  const latest = page.getByRole("region", { name: "Latest reply" });
  await expect(latest).toContainText("Release notes wants to push to main");
  await fetch(`${MOCK}/command-feed`);
  await expect(page.getByRole("region", { name: "Earlier reply" })).toHaveCount(1);
  const [big, small] = await Promise.all([latest.evaluate((el) => parseFloat(getComputedStyle(el).fontSize)), page.getByRole("region", { name: "Earlier reply" }).evaluate((el) => parseFloat(getComputedStyle(el).fontSize))]);
  expect(big).toBeGreaterThan(small * 1.4);
  // The feed's own prompt to the Master is not shown.
  await expect(page.locator(".command-screen__transcript")).not.toContainText("Vendetta command feed");
});

test("a reply nobody asked for comes after a tone; its agent lines are live rows, read without them", async ({ page }) => {
  await silentMicrophone(page);
  const alerts = await watchAlerts(page);
  const narrated = sentFrames(page, ["narrate"]);
  await open(page, "#/");
  await enter(page);
  await alerts.clear();
  await fetch(`${MOCK}/command-feed`);
  const row = page.locator(".agent-row", { hasText: "Release notes" });
  await expect(row).toBeVisible();
  await expect(row.getByRole("img")).toHaveAccessibleName(/approval/i);
  await expect(row.locator(".agent-row__project")).toHaveText("vendetta");
  // A conversation this client has no chat for is a quiet line: its link text, else a stand-in; never the address, never large.
  const unknown = page.locator(".agent-row--unknown");
  await expect(unknown).toHaveCount(2);
  await expect(unknown.nth(0)).toHaveText("An agent this client doesn't know");
  await expect(unknown.nth(1).locator(".agent-row__title")).toHaveText("Old deploy");
  await expect(page.locator(".command-screen__transcript")).not.toContainText("vendetta://conversation/");
  const [small, large] = await Promise.all([unknown.nth(0).evaluate((el) => parseFloat(getComputedStyle(el).fontSize)), page.getByRole("region", { name: "Latest reply" }).evaluate((el) => parseFloat(getComputedStyle(el).fontSize))]);
  expect(small).toBeLessThan(large * 0.7);
  await expect(line(page).getByRole("status")).toHaveText("Speaking", { timeout: 10_000 });
  expect((await alerts.seen()).tones).toEqual(expect.arrayContaining([660, 990]));
  await expect.poll(() => narrated.map((f) => f.text)).toEqual(["Release notes wants to push to main and waits on you."]);
  // The row follows the agent, not the reply.
  await fetch(`${MOCK}/state?topic=t3&state=running`);
  await expect(row.getByRole("img")).toHaveAccessibleName(/running/i);
});

test("a row opens its agent beside the Master, the Master is told, and Escape closes it, then the line", async ({ page }) => {
  await silentMicrophone(page);
  const frames = sentFrames(page, ["command"]);
  await open(page, "#/");
  await enter(page);
  await fetch(`${MOCK}/command-feed`);
  await expect(line(page).getByRole("status")).toHaveText("Speaking", { timeout: 10_000 });
  await page.locator(".agent-row", { hasText: "Release notes" }).click();
  const column = page.getByRole("complementary", { name: "Agent" });
  await expect(column.locator(".chat__head h1")).toHaveText("Release notes");
  await expect(column.locator(".composer")).toBeVisible();
  // Skip stops the reading once it is heard; the line listens, and says whom "it" means.
  await expect(line(page).getByTestId("line-detail")).toContainText("Release notes wants", { timeout: 10_000 });
  await line(page).getByRole("button", { name: "Skip" }).click();
  await expect(line(page).getByTestId("line-detail")).toHaveText("looking at Release notes");
  const looking = frames.at(-1)!;
  expect(looking).toMatchObject({ type: "command", on: true });
  expect(String(looking.looking_at)).toMatch(/^[0-9a-f]{32}$/);
  await page.keyboard.press("Escape");
  await expect(column).toHaveCount(0);
  expect(frames.at(-1)).toEqual({ type: "command", on: true });
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/$/);
  await expect(page.locator(".sidebar")).toBeVisible();
  expect(frames.at(-1)).toEqual({ type: "command", on: false });
});

test("Mute keeps what arrives, counts it, and reads it on unmute", async ({ page }) => {
  await silentMicrophone(page);
  await open(page, "#/");
  await enter(page);
  await page.keyboard.press("m");
  await expect(line(page).getByRole("status")).toHaveText("Muted");
  await fetch(`${MOCK}/command-feed`);
  await expect(page.locator(".agent-row", { hasText: "Release notes" })).toBeVisible();
  await expect(line(page).getByTestId("line-detail")).toHaveText("1 waiting · read when you unmute");
  await line(page).getByRole("button", { name: /Unmute/ }).click();
  await expect(line(page).getByRole("status")).toHaveText("Speaking", { timeout: 10_000 });
});

test("on a narrow window the agent opens as a sheet", async ({ page }) => {
  await silentMicrophone(page);
  await page.setViewportSize({ width: 600, height: 900 });
  await open(page, "#/");
  // Started from the chat list's corner, as on a wide window.
  await page.locator(".sidebar__head").getByRole("button", { name: "Command" }).click();
  await expect(line(page).getByRole("status")).toHaveText("Listening", { timeout: 20_000 });
  await fetch(`${MOCK}/command-feed`);
  await page.locator(".agent-row", { hasText: "Release notes" }).click();
  const sheet = page.locator(".command-column--sheet");
  await expect(sheet).toBeVisible();
  // The line stays below the sheet as a strip: its state, Mute, and End, uncovered.
  const strip = line(page);
  // Measured once the sheet has risen into place.
  await expect.poll(async () => { const [a, b] = [await sheet.boundingBox(), await strip.boundingBox()]; return a!.y + a!.height - b!.y; }).toBeLessThanOrEqual(0.5);
  const stripBox = await strip.boundingBox();
  expect(stripBox!.y + stripBox!.height).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
  await expect(strip.getByTestId("line-detail")).toBeHidden();
  await expect(strip.getByRole("button", { name: /End/ })).toBeVisible();
  await strip.getByRole("button", { name: /Mute/ }).click();
  await expect(strip.getByRole("status")).toHaveText("Muted");
  await page.getByRole("button", { name: "Close agent" }).click();
  await expect(page.locator(".command-column--sheet")).toHaveCount(0);
});

test("Master's chat ends the line for the Master's own chat, as it always was", async ({ page }) => {
  await silentMicrophone(page);
  const frames = sentFrames(page, ["command"]);
  await open(page, "#/");
  await enter(page);
  await page.getByRole("button", { name: "Master's chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/master$/);
  await expect(line(page)).toHaveCount(0);
  await expect(page.locator(".chat__head h1")).toHaveText("Master");
  await expect(page.locator(".chat .composer")).toBeVisible();
  expect(frames.at(-1)).toEqual({ type: "command", on: false });
});

test("Stop while the Master thinks ends its turn, and the line listens again", async ({ page }) => {
  test.setTimeout(60_000);
  await speaking(page);
  const interrupts = agentsSent(page, "interrupt");
  // The Master's turn runs long enough to stop.
  await open(page, "#/", {}, { commandTurn: 20_000 });
  await enter(page);
  await expect(line(page).getByRole("status")).toHaveText("Thinking", { timeout: 20_000 });
  const stop = line(page).getByRole("button", { name: "Stop" });
  await expect(stop).toBeEnabled({ timeout: 10_000 });
  await stop.click();
  await expect.poll(() => interrupts.map((a) => a.topic)).toEqual(["master"]);
  await expect(line(page).getByRole("status")).toHaveText("Listening", { timeout: 10_000 });
  await expect(page.locator(".agent-row")).toHaveCount(0);
});
