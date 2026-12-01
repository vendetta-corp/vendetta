// Typing in a long chat: 400 messages, half of them long Markdown replies, every one
// loaded. Records how long each key takes to reach the screen and the long tasks
// meanwhile, and prints them. Run on its own: `bunx playwright test e2e/chat-perf.spec.ts --project=chrome`.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

/** Nineteen keys in twenty reach the screen within this, on a busy machine too. */
const KEY_P95 = 100;

test.describe.configure({ timeout: 240_000 });

/** Each key's time from its event to the frame after the field took it. */
async function watchKeys(page: Page) {
  await page.evaluate(() => {
    const keys: number[] = [];
    (window as unknown as { keys: number[] }).keys = keys;
    document.addEventListener(
      "input",
      (event) => {
        const start = event.timeStamp;
        requestAnimationFrame(() => setTimeout(() => keys.push(performance.now() - start), 0));
      },
      true,
    );
  });
}

test("typing in a long chat of long Markdown replies stays quick", async ({ page }) => {
  await open(page, "#/");
  await fetch(`${MOCK}/window?n=20`);
  await fetch(`${MOCK}/restart?topic=t-long&add=400&long=1`);
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await page.goto("/#/topic/t-long");
  const chat = page.getByRole("main", { name: "Long chat" });
  await expect(chat.getByText("Status 399")).toBeVisible();
  // Up to the top until every older page is in, and Show earlier lays them all out.
  const scroller = chat.locator(".chat__scroll");
  await scroller.hover();
  const rows = chat.locator(".chat__scroll [data-message]");
  for (let i = 0; i < 200 && (await rows.count()) < 400; i++) {
    const earlier = chat.getByRole("button", { name: "Show earlier messages" });
    if (await earlier.isVisible()) await earlier.click();
    else await page.mouse.wheel(0, -4000);
  }
  await expect(rows).toHaveCount(400, { timeout: 60_000 });

  await watchKeys(page);
  const box = chat.getByRole("textbox", { name: "Message" });
  await box.click();
  const tasks = await page.evaluate(() => {
    const all: number[] = [];
    (window as unknown as { tasks: number[] }).tasks = all;
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) all.push(e.duration);
    }).observe({ type: "longtask" });
    return all.length;
  });
  await page.keyboard.type("A quick note while the agent works on the chat.", { delay: 30 });
  await expect(box).toHaveText("A quick note while the agent works on the chat.");
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  const keys = await page.evaluate(() => (window as unknown as { keys: number[] }).keys);
  const long = await page.evaluate(() => (window as unknown as { tasks: number[] }).tasks);
  const sorted = [...keys].sort((a, b) => a - b);
  const at = (q: number) => Math.round(sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))]);
  console.log(
    "chat-perf",
    JSON.stringify({ keys: keys.length, p50: at(0.5), p95: at(0.95), max: Math.round(sorted.at(-1) ?? 0), longTasks: long.length - tasks, longest: Math.round(Math.max(0, ...long)) }),
  );
  expect(keys.length).toBeGreaterThan(40);
  expect(at(0.95), "keys reach the screen quickly").toBeLessThan(KEY_P95);
});
