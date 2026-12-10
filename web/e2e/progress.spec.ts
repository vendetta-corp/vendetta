// How an agent's Progress strip and its plan fit a phone, which needs a browser's layout. What
// the strip, card, and updates say, and replying to an item: src/ui/progress.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const SHOTS = process.env.PROGRESS_SHOTS;

async function step(topic: string, n: number) {
  expect((await fetch(`${MOCK}/progress?topic=${topic}&step=${n}`)).ok).toBe(true);
}

async function shot(page: Page, name: string) {
  if (!SHOTS) return;
  // After the list's opening fade.
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

test("the strip fits a phone", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.setViewportSize({ width: 390, height: 844 });
  await step("t4", 0);
  await step("t4", 1);
  const strip = page.locator(".working");
  await expect(strip.locator(".working__step")).toHaveText("Tests for expired tokens");
  const line = (await strip.locator(".working__line").boundingBox())!;
  expect(line.height).toBeLessThanOrEqual(40);
  expect(line.x + line.width).toBeLessThanOrEqual(390);
  await shot(page, "phone-strip-collapsed");
  await page.getByRole("button", { name: "Show Progress" }).click();
  await expect(strip.locator(".progress-item")).toHaveCount(5);
  const fits = await strip.evaluate((el) => el.scrollWidth <= el.clientWidth + 1);
  expect(fits).toBe(true);
  await shot(page, "phone-strip-expanded");
  await page.getByRole("button", { name: "Hide Progress" }).click();
  await page.getByRole("main").getByRole("group", { name: "Progress", exact: true }).getByRole("button", { name: "Reply to Fix login token refresh" }).click();
  await shot(page, "phone-item-reply");
});

test("a narrow strip keeps its counts and time, shortens blocked to its mark, and shows the item's mark alone only when a few characters won't fit", async ({ page }) => {
  await open(page, "#/topic/t1");
  const plan = await (await fetch(`${MOCK}/progress?topic=t1&plan=1`)).json();
  plan.rev += 1;
  plan.summary.blocked = 1;
  plan.phases[0].items[2].status = "blocked";
  expect((await fetch(`${MOCK}/progress?topic=t1&set=${encodeURIComponent(JSON.stringify(plan))}`)).ok).toBe(true);
  const strip = page.getByRole("main", { name: "Web client parity" }).locator(".working");
  await expect(strip.locator(".working__blocked-full")).toHaveText("1 blocked");
  expect(await strip.locator(".working__blocked").evaluate((el) => getComputedStyle(el, "::before").content)).toBe('"·"');
  await expect(strip.locator(".working__step")).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  // Short of room: ⚠1, and the item's text still takes what is left.
  await expect(strip.locator(".working__blocked-full")).toBeHidden();
  await expect(strip.locator(".working__blocked-short")).toHaveText("1");
  expect(await strip.locator(".working__blocked").evaluate((el) => getComputedStyle(el, "::before").content)).toBe("none");
  await expect(strip.locator(".working__step")).toBeVisible();
  await expect(strip.locator(".working__step")).toHaveCSS("text-overflow", "ellipsis");
  for (const part of [".working__elapsed", ".working__count"]) {
    const el = strip.locator(part);
    await expect(el).toBeVisible();
    expect(await el.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  }
  await shot(page, "phone-strip-narrow");
  // Too narrow for a few characters: the mark alone; the counts and time stay whole.
  await page.setViewportSize({ width: 250, height: 844 });
  await expect(strip.locator(".working__focus")).toHaveClass(/is-mark-only/);
  await expect(strip.locator(".working__step")).toBeHidden();
  await expect(strip.locator(".working__focus .progress-mark")).toBeVisible();
  await expect(strip.locator(".working__count")).toHaveText("1/5");
  await expect(strip.locator(".working__elapsed")).toBeVisible();
  // Room again, the text comes back.
  await page.setViewportSize({ width: 1600, height: 1000 });
  await expect(strip.locator(".working__step")).toBeVisible();
});

test("a long plan and many updates, opened on a phone, keep the chat its width", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  // The plan is there before the chat opens, its item in progress longer than the strip.
  const item = (id: number, text: string, status: string) => ({ id: `${id}`, text, status });
  const items = [
    item(1, "#18: the app gets the last 20 messages per chat, older ones load on scroll (server, iOS, web)", "active"),
    item(2, "#18: voice clips stored like media; memory cache LRU ~32 MB", "active"),
    item(3, "Trust the company folder's vendetta.toml: adopt its 8 agents first, then take schedules out of one copy", "pending"),
    item(4, "Check on the phone: scroll hold, new agent flow, Progress strip", "pending"),
    item(5, "Web e2e flakes: chat.spec.ts:55, alerts-and-states.spec.ts:201", "pending"),
    ...["Deployed, people updated; iOS on TestFlight", "New agent opens its chat at once (fast create)", "Scroll hold (iOS, web)",
      "Progress live: strip, card, updates, item replies, /progress", "Container + people's vendetta.toml", "Batches 1-2, 2 s scan",
      "Owner-only actions need a visible terminal", "Messaging split, test speed + cuts, test fixes"].map((text, i) => item(6 + i, text, "done")),
  ];
  const plan = {
    id: "p-long", rev: 40,
    summary: { done: 8, total: 13, active: 2, pending: 3, blocked: 0, abandoned: 0, now: items[0], next: items[2], last_done: items[12] },
    phases: [{ name: "Now", items: items.slice(0, 2) }, { name: "For you", items: items.slice(2, 4) }, { name: "Next", items: items.slice(4, 5) }, { name: "Done", items: items.slice(5) }],
  };
  await open(page);
  for (let n = 0; n < 5; n++) for (const s of [0, 1, 2, 3]) await step("t4", s);
  expect((await fetch(`${MOCK}/progress?topic=t4&set=${encodeURIComponent(JSON.stringify(plan))}`)).ok).toBe(true);
  // Opened afresh, as the phone opens it: the plan, the card, and the updates all there at once.
  await page.goto("/#/topic/t4");
  await page.reload();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.locator(".working__count")).toHaveText("8/13", { timeout: 15_000 });
  await expect(chat.getByRole("group", { name: "Progress update" }).first()).toBeAttached();
  const fits = () => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth && [...document.querySelectorAll(".working, .progress-update, .progress-card, .composer")].every((el) => {
    const box = el.getBoundingClientRect();
    return box.left >= 0 && box.right <= window.innerWidth + 0.5;
  }));
  expect(await fits()).toBe(true);
  await shot(page, "phone-long-plan");
  await page.getByRole("button", { name: "Show Progress" }).click();
  await expect(chat.locator(".working .progress-item")).toHaveCount(13);
  expect(await fits()).toBe(true);
  await shot(page, "phone-long-plan-open");
});
