// A snapshot carries each chat's 20 newest messages: scrolling up loads older ones without moving what shows. A reconnect's fill: src/ui/older.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test, online } from "./helpers";

const older = async () => (await (await fetch(`${MOCK}/older`)).json()) as { topic?: string; before: string }[];
const settled = (page: Page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));

/** The message rows the chat lays out, top to bottom. */
const laidOut = (page: Page) => page.locator(".chat__scroll [data-message]").evaluateAll((rows) => rows.map((r) => (r as HTMLElement).dataset.message!));

test("scrolling up to a long chat's top loads its older messages a page at a time, holding what shows", async ({ page }) => {
  await open(page, "#/");
  // Older pages wait until released, so their loading shows however slow the host.
  await fetch(`${MOCK}/window?n=20&hold`);
  // The plugin restarted with a long chat this browser never held.
  await fetch(`${MOCK}/restart?topic=t-long&add=120`);
  await online(page);
  await page.goto("/#/topic/t-long");
  const chat = page.getByRole("main", { name: "Long chat" });
  await expect(chat.getByText("While away 119.")).toBeVisible();
  expect(await laidOut(page)).toHaveLength(20);
  expect(await older()).toHaveLength(0);
  const scroller = chat.locator(".chat__scroll");
  await scroller.hover();
  // Up to the top: the oldest of the 20 shows, and older ones load above it.
  // No more turns of the wheel than that takes: a Mac's glides on by those left over, once there is room again.
  await expect(async () => {
    const top = await scroller.evaluate((el) => el.scrollTop);
    if (top > 0) await page.mouse.wheel(0, -top);
    expect(top).toBe(0);
  }).toPass();
  const loading = chat.getByText("Loading earlier messages");
  await expect(loading).toBeVisible();
  const anchor = "While away 100.";
  const before = await chat.getByText(anchor, { exact: true }).evaluate((el) => el.getBoundingClientRect().top);
  await fetch(`${MOCK}/older-release`);
  await expect(loading).toBeHidden();
  await settled(page);
  const after = await chat.getByText(anchor, { exact: true }).evaluate((el) => el.getBoundingClientRect().top);
  expect(Math.abs(after - before), "what showed stays where it was").toBeLessThanOrEqual(1);
  await expect(chat.getByText("While away 50.", { exact: true })).toBeAttached();
  expect(await laidOut(page)).toHaveLength(70);
  // Up again: the last 50, and nothing more to load.
  for (let i = 0; i < 30; i++) await page.mouse.wheel(0, -900);
  await expect(chat.getByText("While away 0.", { exact: true })).toBeAttached();
  await expect.poll(async () => (await older()).length).toBe(2);
  await expect(chat.getByTestId("older-messages")).toHaveCount(0);
  const ids = await laidOut(page);
  expect(ids).toHaveLength(120);
  expect(new Set(ids).size).toBe(120);
});

test("a live chat drawn from the message log holds what shows as its earlier rows come", async ({ page }) => {
  await open(page, "#/");
  await fetch(`${MOCK}/log/fail?worker=w-desk&older=1&on=1`);
  await fetch(`${MOCK}/log/live?topic=t1&chat=c-long`);
  await page.goto("/#/topic/t1");
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(chat.getByText("Migration step 120", { exact: true })).toBeVisible();
  const scroller = chat.locator(".chat__scroll");
  await scroller.hover();
  await expect(async () => {
    const top = await scroller.evaluate((el) => el.scrollTop);
    if (top > 0) await page.mouse.wheel(0, -top);
    expect(top).toBe(0);
  }).toPass();
  const again = chat.getByRole("button", { name: /Earlier messages couldn't be read/ });
  await expect(again).toBeVisible();
  await expect(page.locator(".toast")).toHaveCount(0);
  const anchor = chat.getByText("Migration step 74", { exact: true });
  const at = () => anchor.evaluate((el) => el.getBoundingClientRect().top);
  const before = await at();
  await fetch(`${MOCK}/log/fail?worker=w-desk&older=1&on=0`);
  await again.click();
  await expect(chat.getByText("Migration step 40", { exact: true })).toBeAttached();
  await settled(page);
  expect(Math.abs((await at()) - before), "what showed stays where it was").toBeLessThanOrEqual(1);
  // The rest as the reader goes up, each once.
  for (let i = 0; i < 40; i++) await page.mouse.wheel(0, -900);
  await expect(chat.getByText("Migration step 1", { exact: true })).toBeAttached();
  const ids = (await laidOut(page)).filter((id) => id.startsWith("c-long."));
  expect(ids).toHaveLength(120);
  expect(new Set(ids).size).toBe(120);
});
