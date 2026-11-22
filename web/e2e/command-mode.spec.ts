// Command mode: the open line to the Master. Entering and leaving tell Vendetta,
// a reply's agent lines draw as live rows, a row opens its agent beside the
// Master, and Mute keeps what arrives until it is lifted.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, sentFrames, test, watchAlerts } from "./helpers";

/** A microphone that hears nothing, so the line listens and never sends. */
async function silentMicrophone(page: Page) {
  await page.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => new AudioContext().createMediaStreamDestination().stream;
  });
}

const line = (page: Page) => page.getByRole("region", { name: "Command line" });

async function enter(page: Page) {
  await page.locator(".sidebar__nav").getByRole("button", { name: "Command" }).click();
  await expect(page).toHaveURL(/#\/command$/);
  await expect(line(page).getByRole("status")).toHaveText("Listening", { timeout: 20_000 });
}

test("the Command entry opens the line, tells Vendetta, and End closes it", async ({ page }) => {
  await silentMicrophone(page);
  const frames = sentFrames(page, ["command"]);
  await open(page, "#/");
  await enter(page);
  await expect(page.locator(".chat__head h1")).toHaveText("Command");
  // Voice only: no composer under the Master's chat.
  await expect(page.locator(".chat .composer")).toHaveCount(0);
  expect(frames).toEqual([{ type: "command", on: true }]);
  await line(page).getByRole("button", { name: /End/ }).click();
  await expect(page).toHaveURL(/#\/topic\/master$/);
  await expect(line(page)).toHaveCount(0);
  expect(frames.at(-1)).toEqual({ type: "command", on: false });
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
  // A conversation this client has no chat for stays a link.
  await expect(page.locator(".chat .md a", { hasText: "vendetta://conversation/00000000000000000000000000000000" })).toBeVisible();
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
  // Skip stops the reading; the line listens, and says whom "it" means.
  await line(page).getByRole("button", { name: "Skip" }).click();
  await expect(line(page).getByTestId("line-detail")).toHaveText("looking at Release notes");
  const looking = frames.at(-1)!;
  expect(looking).toMatchObject({ type: "command", on: true });
  expect(String(looking.looking_at)).toMatch(/^[0-9a-f]{32}$/);
  await page.keyboard.press("Escape");
  await expect(column).toHaveCount(0);
  expect(frames.at(-1)).toEqual({ type: "command", on: true });
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/topic\/master$/);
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
  // A phone starts it from the chat list's corner.
  await page.locator(".sidebar__head").getByRole("button", { name: "Command" }).click();
  await expect(line(page).getByRole("status")).toHaveText("Listening", { timeout: 20_000 });
  await fetch(`${MOCK}/command-feed`);
  await page.locator(".agent-row", { hasText: "Release notes" }).click();
  await expect(page.locator(".command-column--sheet")).toBeVisible();
  await page.getByRole("button", { name: "Close agent" }).click();
  await expect(page.locator(".command-column--sheet")).toHaveCount(0);
});

test("Talk to Master on the command screen ends the line for voice mode in the Master's chat", async ({ page }) => {
  await silentMicrophone(page);
  const frames = sentFrames(page, ["command"]);
  await open(page, "#/");
  await enter(page);
  await page.getByRole("button", { name: "Talk to Master" }).click();
  await expect(page).toHaveURL(/#\/topic\/master$/);
  await expect(page.locator(".voice-panel")).toBeVisible();
  // It stays off: the next frames do not open the line again.
  await page.waitForTimeout(500);
  await expect(line(page)).toHaveCount(0);
  expect(frames.at(-1)).toEqual({ type: "command", on: false });
});
