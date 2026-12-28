// The link going bad under the web client: a socket that goes silent while it
// looks open, reconnects refused, and what the owner's sends become.
import { type Page, expect } from "@playwright/test";
import { online, settled, test } from "./helpers";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const SHOTS = process.env.SHOTS;

async function open(page: Page, route = "#/") {
  // Desktop screenshots at 1280x800.
  if ((page.viewportSize()?.width ?? 0) > 1280) await page.setViewportSize({ width: 1280, height: 800 });
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

/** Makes the link go bad: `silent`, `refuse`, `deaf`, `drop`, or `clear`. */
const link = async (...what: string[]): Promise<{ heard: string[]; unread: string[]; refusing: boolean }> => (await fetch(`${MOCK}/link?${what.join("&")}`)).json();

/**
 * Clears the link and taps the banner to retry. The app retries on its own too, on a timer:
 * should that timer fire between the link clearing and the tap, the banner is gone before
 * the tap lands. The page's timers hold still from just before the link clears until the
 * tap has brought it back, so only the tap can.
 */
async function clearAndTapRetry(page: Page) {
  // The page's clock runs on while it is read; an instant it has passed by then is refused.
  await expect(async () => page.clock.pauseAt(new Date((await page.evaluate(() => Date.now())) + 50))).toPass();
  // Waiting, with the timers held: nothing changes it now but the tap.
  const banner = page.locator(".banner--button:visible").first();
  await expect(banner).toBeVisible();
  await link("clear");
  await banner.click();
  await online(page);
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

/** The link's last frame falls 16 s behind: past the 15 s a send trusts it, short of the 62.5 s its heartbeat closes it at. */
async function quietPast15s(page: Page) {
  await page.clock.setSystemTime((await page.evaluate(() => Date.now())) + 16_000);
}

test.setTimeout(60_000);

test("a send on a dead link, with no fresh one to be had, waits, saying so within about 11 s, and goes once", async ({ page }) => {
  // The page's clock runs as usual until the retry tap holds it.
  await page.clock.install();
  await open(page, "#/topic/t4");
  await link("silent", "refuse");
  // Quiet past 15 s, the link must prove itself before a send goes.
  await quietPast15s(page);
  const at = await send(page, "Are you there?");
  const waits = mine(page, "Are you there?").locator(".receipt");
  await expect(waits).toContainText("Its chat can't be reached. It goes by itself once it can.", { timeout: 15_000 });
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
  // It goes by itself, once.
  await expect(waits).toHaveText("Read");
  expect((await link()).heard).toHaveLength(1);
});

test("a send on a link silent past 15 s goes on a fresh one, once", async ({ page }) => {
  await page.clock.install();
  await open(page, "#/topic/t4");
  await link("silent");
  await quietPast15s(page);
  const at = await send(page, "Still with me?");
  await expect(mine(page, "Still with me?").locator(".receipt")).toHaveText("Read", { timeout: 15_000 });
  // A 3 s ping, then the fresh link.
  expect((Date.now() - at) / 1000).toBeLessThan(8);
  expect((await link()).heard).toHaveLength(1);
  await expect(mine(page, "Still with me?")).toHaveCount(1);
});

test("a send whose link died after it went goes on each next one, and asks Send this again? once Vendetta can't say whether it arrived", async ({ page }) => {
  await open(page, "#/topic/t4");
  // The sends reach Vendetta and go unanswered, on this connection and the next.
  await link("deaf");
  await send(page, "First thought");
  await send(page, "Second thought");
  await expect.poll(async () => (await link()).unread.length).toBe(2);
  await link("drop");
  // Each goes again once on the fresh connection, under its own ID, still sending.
  await expect.poll(async () => (await link()).unread.length, { timeout: 15_000 }).toBe(4);
  const { unread } = await link();
  expect(unread.slice(2)).toEqual(unread.slice(0, 2));
  const first = mine(page, "First thought");
  await expect(first.locator(".failed-mark")).toHaveCount(0);
  // And again on the one after; Vendetta forgot what it took by then.
  await fetch(`${MOCK}/lost?forget`);
  await link("drop");
  await expect.poll(async () => (await link()).unread.length, { timeout: 15_000 }).toBe(6);
  await expect(first.locator(".failed-mark")).toHaveCount(0);
  await link("clear");
  await link("drop");
  await expect(first.locator(".failed-mark")).toContainText("Not confirmed", { timeout: 20_000 });
  await expect(mine(page, "Second thought").locator(".failed-mark")).toContainText("Not confirmed");
  await online(page);
  const { heard } = await link();
  await first.locator(".failed-mark").click();
  const ask = page.getByRole("dialog", { name: "Send this again?" });
  await expect(ask).toContainText("Check the chat first: sent again, it may run twice.");
  if (SHOTS) {
    // Once it has faded in.
    await settled(page);
    await page.screenshot({ path: `${SHOTS}/send-again-desktop.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await settled(page);
    await page.screenshot({ path: `${SHOTS}/send-again-phone.png` });
    await page.setViewportSize({ width: 1280, height: 800 });
  }
  await ask.getByRole("button", { name: "Discard" }).click();
  await expect(first).toHaveCount(0);
  const second = mine(page, "Second thought");
  await second.locator(".failed-mark").click();
  await page.getByRole("dialog", { name: "Send this again?" }).getByRole("button", { name: "Send again" }).click();
  await expect(second.locator(".receipt")).toHaveText("Read");
  await expect(second).toHaveCount(1);
  expect((await link()).heard).toEqual([...heard, unread[1]]);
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
  await expect(page.locator('[data-link="online"]')).toBeVisible({ timeout: 5_000 });
});
