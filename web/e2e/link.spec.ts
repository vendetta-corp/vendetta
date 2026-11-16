// The link going bad under the web client: a socket that goes silent while it
// looks open, reconnects refused, and what the owner's sends become.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const SHOTS = process.env.SHOTS;

async function open(page: Page, route = "#/") {
  // Desktop screenshots at 1280x800.
  if ((page.viewportSize()?.width ?? 0) > 1280) await page.setViewportSize({ width: 1280, height: 800 });
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  // A fresh load fetches every module from the dev server and connects: give it time on a busy machine.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
}

/** Makes the link go bad: `silent`, `refuse`, `drop`, or `clear`. */
const link = async (...what: string[]): Promise<{ heard: string[]; refusing: boolean }> => (await fetch(`${MOCK}/link?${what.join("&")}`)).json();

/**
 * Clears the link and taps the banner to retry. The app retries on its own too, on a timer:
 * should that timer fire between the link clearing and the tap, the banner is gone before
 * the tap lands. The page's timers hold still from just before the link clears until the
 * tap has brought it back, so only the tap can.
 */
async function clearAndTapRetry(page: Page) {
  await page.clock.pauseAt(new Date((await page.evaluate(() => Date.now())) + 1));
  // Waiting, with the timers held: nothing changes it now but the tap.
  const banner = page.locator(".banner--button:visible").first();
  await expect(banner).toBeVisible();
  await link("clear");
  await banner.click();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await page.clock.resume();
}

/** Sends a message from the open chat; the time it went, in ms. */
async function send(page: Page, text: string): Promise<number> {
  await page.getByLabel("Message", { exact: true }).fill(text);
  const at = Date.now();
  await page.keyboard.press("Enter");
  return at;
}

const mine = (page: Page, text: string) => page.locator(".message--owner", { hasText: text });

test.setTimeout(60_000);

test("a send on a dead link, with no fresh one to be had, reads Offline. Not sent. within about 11 s", async ({ page }) => {
  // The page's clock runs as usual until the retry tap holds it.
  await page.clock.install();
  await open(page, "#/topic/t4");
  await link("silent", "refuse");
  // Quiet past 15 s, the link must prove itself before a send goes.
  await page.waitForTimeout(16_000);
  const at = await send(page, "Are you there?");
  const failed = mine(page, "Are you there?").locator(".failed-mark");
  await expect(failed).toContainText("Offline. Not sent.", { timeout: 15_000 });
  const took = (Date.now() - at) / 1000;
  expect(took).toBeGreaterThan(10);
  expect(took).toBeLessThan(13.5);
  expect((await link()).heard).toEqual([]);
  // Above the chat list too, worded as on iOS, until the owner retries.
  const banner = page.locator(".sidebar").getByRole("button", { name: "Offline · tap to retry" });
  await expect(banner).toBeVisible({ timeout: 15_000 });
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/offline-desktop.png` });
  await clearAndTapRetry(page);
  await expect(page.locator(".sidebar .banner")).toHaveCount(0);
  // Not sent, it goes again at once.
  await failed.click();
  await expect(mine(page, "Are you there?").locator(".receipt")).toHaveText("Read");
});

test("a send on a link silent past 15 s goes on a fresh one, once", async ({ page }) => {
  await open(page, "#/topic/t4");
  await link("silent");
  await page.waitForTimeout(16_000);
  const at = await send(page, "Still with me?");
  await expect(mine(page, "Still with me?").locator(".receipt")).toHaveText("Read", { timeout: 15_000 });
  // A 3 s ping, then the fresh link.
  expect((Date.now() - at) / 1000).toBeLessThan(8);
  expect((await link()).heard).toHaveLength(1);
  await expect(mine(page, "Still with me?")).toHaveCount(1);
});

test("a send whose link died after it went asks Send this again?, to discard or send once more", async ({ page }) => {
  await open(page, "#/topic/t4");
  // Heard from lately, the link looks fine: the sends go into a dead socket.
  await link("silent");
  await send(page, "First thought");
  await send(page, "Second thought");
  await link("drop");
  const first = mine(page, "First thought");
  await expect(first.locator(".failed-mark")).toContainText("Not confirmed", { timeout: 20_000 });
  await first.locator(".failed-mark").click();
  const ask = page.getByRole("dialog", { name: "Send this again?" });
  await expect(ask).toContainText("The connection dropped before Muxscope confirmed it, so it may have it already.");
  if (SHOTS) {
    // Once it has faded in.
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${SHOTS}/send-again-desktop.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${SHOTS}/send-again-phone.png` });
    await page.setViewportSize({ width: 1280, height: 800 });
  }
  await ask.getByRole("button", { name: "Discard" }).click();
  await expect(first).toHaveCount(0);
  const second = mine(page, "Second thought");
  await second.locator(".failed-mark").click();
  await page.getByRole("dialog", { name: "Send this again?" }).getByRole("button", { name: "Send Again" }).click();
  await expect(second.locator(".receipt")).toHaveText("Read");
  await expect(second).toHaveCount(1);
  expect((await link()).heard).toHaveLength(1);
});

test("the chat list says the link is down, at phone width too", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.clock.install();
  await open(page);
  await link("refuse", "drop");
  const banner = page.getByRole("button", { name: "Offline · tap to retry" });
  await expect(banner.first()).toBeVisible({ timeout: 15_000 });
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/offline-phone.png` });
  await clearAndTapRetry(page);
});

test("going offline shows the link down at once, and coming back online replaces it", async ({ page, context }) => {
  await open(page);
  await context.setOffline(true);
  await page.evaluate(() => window.dispatchEvent(new Event("offline")));
  await expect(page.locator(".sidebar .banner")).toBeVisible();
  await context.setOffline(false);
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 5_000 });
});
