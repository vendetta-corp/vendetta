// A snapshot carries each chat's 20 newest messages: scrolling up loads older ones without moving what shows, and a reconnect fills what it missed.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const older = async () => (await (await fetch(`${MOCK}/older`)).json()) as { topic?: string; before: string }[];
const settled = (page: Page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));

/** The message rows the chat lays out, top to bottom. */
const laidOut = (page: Page) => page.locator(".chat__scroll [data-message]").evaluateAll((rows) => rows.map((r) => (r as HTMLElement).dataset.message!));

test("scrolling up to a long chat's top loads its older messages a page at a time, holding what shows", async ({ page }) => {
  await open(page, "#/");
  await fetch(`${MOCK}/window?n=20&delay=400`);
  // The plugin restarted with a long chat this browser never held.
  await fetch(`${MOCK}/restart?topic=t-long&add=120`);
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await page.goto("/#/topic/t-long");
  const chat = page.getByRole("main", { name: "Long chat" });
  await expect(chat.getByText("While away 119.")).toBeVisible();
  expect(await laidOut(page)).toHaveLength(20);
  expect(await older()).toHaveLength(0);
  const scroller = chat.locator(".chat__scroll");
  await scroller.hover();
  // Up to the top: the oldest of the 20 shows, and older ones load above it.
  for (let i = 0; i < 12; i++) await page.mouse.wheel(0, -900);
  const loading = chat.getByText("Loading earlier messages");
  await expect(loading).toBeVisible();
  const anchor = "While away 100.";
  const before = await chat.getByText(anchor, { exact: true }).evaluate((el) => el.getBoundingClientRect().top);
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

test("a reconnect after a restart fills the messages between what was held and the snapshot", async ({ page }) => {
  await open(page, "#/topic/t4");
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const held = await laidOut(page);
  expect(held.length).toBeGreaterThan(0);
  await fetch(`${MOCK}/window?n=20`);
  // 80 came while away; the restarted plugin's snapshot carries the 20 newest.
  await fetch(`${MOCK}/restart?topic=t4&add=80`);
  await expect(chat.getByText("While away 79.")).toBeVisible({ timeout: 15_000 });
  // Asked without scrolling: a page of 50, then the rest down to what was held.
  await expect.poll(async () => (await older()).length).toBe(2);
  expect((await older()).every((r) => r.topic === "t4")).toBe(true);
  // More than the window shows: Show earlier lays out the rest, held here.
  const earlier = chat.getByRole("button", { name: "Show earlier messages" });
  while (await earlier.isVisible()) await earlier.click();
  await expect(chat.getByText("While away 0.", { exact: true })).toBeAttached();
  const ids = await laidOut(page);
  for (const id of held) expect(ids).toContain(id);
  expect(new Set(ids).size).toBe(ids.length);
  expect(ids.length).toBe(held.length + 80);
});
