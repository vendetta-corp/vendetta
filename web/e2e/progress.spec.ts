// An agent's Progress: the strip above the composer, the card and updates in the chat,
// and replying to an item, played from fixtures/app/progress-plan.json through the mock.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, sentFrames } from "./helpers";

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

test("the strip sums up the plan, whatever the agent's state, and goes when it is cleared", async ({ page }) => {
  await open(page, "#/topic/t4");
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const strip = chat.locator(".working");
  await expect(strip).toHaveCount(0);
  await step("t4", 0);
  // Not working: the word Progress, no dot, the count, and the item in progress.
  await expect(strip.locator(".working__label")).toHaveText("Progress");
  await expect(strip.locator(".dots")).toHaveCount(0);
  await expect(strip.locator(".working__count")).toHaveText("0/5");
  await expect(strip.locator(".working__step")).toHaveText("Fix login token refresh");
  await expect(strip.locator(".working__focus").getByRole("img", { name: "In progress" })).toBeVisible();
  await expect(strip.locator(".working__blocked")).toHaveCount(0);
  await step("t4", 1);
  await expect(strip.locator(".working__count")).toHaveText("1/5");
  await expect(strip.locator(".working__step")).toHaveText("Tests for expired tokens");
  await step("t4", 2);
  await step("t4", 3);
  // Nothing in progress: the next item.
  await expect(strip.locator(".working__count")).toHaveText("2/5");
  await expect(strip.locator(".working__step")).toHaveText("Migrate stored sessions");
  await shot(page, "strip-collapsed");
  // All done, it stays, naming the last done.
  await step("t4", 4);
  await expect(strip.locator(".working__count")).toHaveText("5/5");
  await expect(strip.locator(".working__step")).toHaveText("Ship to the phone build");
  // An older revision of the plan changes nothing on the strip.
  await step("t4", 1);
  await expect(strip.locator(".working__count")).toHaveText("5/5");
  // The steps' messages have all arrived: the card, and the updates of steps 1
  // and 2 and of step 1 played again.
  await expect(chat.getByRole("group", { name: "Progress", exact: true })).toHaveCount(1);
  await expect(chat.getByRole("group", { name: "Progress update" })).toHaveCount(3);
  // Cleared: the strip goes, and the chat posts nothing.
  const count = await chat.locator(".message").count();
  await step("t4", 6);
  await expect(strip).toHaveCount(0);
  await expect(chat.locator(".message")).toHaveCount(count);
});

test("while the agent works the strip is its working line, without the tool call", async ({ page }) => {
  await open(page, "#/topic/t1");
  const chat = page.getByRole("main", { name: "Web client parity" });
  await step("t1", 0);
  const strip = chat.locator(".working");
  await expect(strip.locator(".working__label")).toHaveText("Working");
  await expect(strip.locator(".dots")).toBeVisible();
  await expect(strip.locator(".working__elapsed")).toBeVisible();
  await expect(strip.locator(".working__count")).toHaveText("0/5");
  await expect(strip.locator(".working__step")).toHaveText("Fix login token refresh");
  await expect(strip.locator(".tool-line")).toHaveCount(0);
  await expect(strip).not.toContainText("bun run e2e");
});

test("a blocked item counts in the strip", async ({ page }) => {
  await open(page, "#/topic/t4");
  const plan = await (await fetch(`${MOCK}/progress?topic=t4&plan=1`)).json();
  const strip = page.getByRole("main", { name: "Checkout copy" }).locator(".working");
  await expect(strip.locator(".working__count")).toHaveText("1/5");
  await expect(strip.locator(".working__blocked")).toHaveCount(0);
  plan.rev += 1;
  plan.summary.blocked = 1;
  plan.summary.pending -= 1;
  plan.phases[0].items[2].status = "blocked";
  expect((await fetch(`${MOCK}/progress?topic=t4&set=${encodeURIComponent(JSON.stringify(plan))}`)).ok).toBe(true);
  await expect(strip.locator(".working__blocked-full")).toHaveText("1 blocked");
  await strip.getByRole("button", { name: "Show Progress" }).click();
  await expect(strip.locator(".progress-item").nth(2).getByRole("img", { name: "Blocked" })).toBeVisible();
});

test("the strip opens the plan: each item with its status, chat, change, and reply", async ({ page }) => {
  await open(page, "#/topic/t4");
  await step("t4", 0);
  await step("t4", 1);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const toggle = chat.getByRole("button", { name: "Show Progress" });
  await toggle.click();
  const list = chat.locator(".working__plan");
  const items = list.locator(".progress-item");
  await expect(items).toHaveCount(5);
  await expect(items.nth(0).getByRole("img", { name: "Done" })).toBeVisible();
  await expect(items.nth(1).getByRole("img", { name: "In progress" })).toBeVisible();
  await expect(items.nth(2).getByRole("img", { name: "Pending" })).toBeVisible();
  // The change holding its work opens its page.
  await expect(items.nth(0).getByRole("link", { name: "Changes" })).toHaveAttribute("href", "#/p/diff/change-ab12cd34");
  await expect(items.nth(1).getByRole("link", { name: "Changes" })).toHaveCount(0);
  // Every item takes a reply; only linked ones open a chat.
  await expect(list.getByRole("button", { name: /^Reply to / })).toHaveCount(5);
  await expect(items.nth(3).locator(".progress-link")).toHaveCount(0);
  // Who does it, by the chat's name; a reply in it says so.
  await expect(items.nth(0).getByRole("button", { name: "Open Reply in Web client parity" })).toBeVisible();
  await shot(page, "strip-expanded");
  // Its chat opens as a reference does.
  await items.nth(1).getByRole("button", { name: "Open Resumed audit" }).click();
  await expect(page.getByRole("main", { name: "Resumed audit" })).toBeVisible();
  // Open stays open, chat to chat.
  await page.goto("/#/topic/t4");
  await expect(chat.locator(".working__plan .progress-item")).toHaveCount(5);
  await chat.getByRole("button", { name: "Hide Progress" }).click();
  await expect(chat.locator(".working__plan")).toHaveCount(0);
});

test("the chat shows the card once and a short update for each change, edited while newest", async ({ page }) => {
  await open(page, "#/topic/t4");
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await step("t4", 0);
  const card = chat.getByRole("group", { name: "Progress", exact: true });
  await expect(card).toHaveCount(1);
  await expect(card.locator(".progress-count")).toHaveText("0/5");
  await expect(card.locator(".progress-item")).toHaveCount(5);
  await expect(card.getByRole("button", { name: /^Reply to / })).toHaveCount(5);
  await step("t4", 1);
  const updates = chat.getByRole("group", { name: "Progress update" });
  await expect(updates).toHaveCount(1);
  await expect(updates.nth(0).locator(".progress-count")).toHaveText("1/5");
  await expect(updates.nth(0).locator(".progress-change__text")).toHaveText(["Fix login token refresh", "Tests for expired tokens"]);
  // The card shows the plan as created; the strip shows it now.
  await expect(card.locator(".progress-count")).toHaveText("0/5");
  await step("t4", 2);
  await expect(updates).toHaveCount(2);
  await expect(updates.nth(1).locator(".progress-change.is-added .progress-change__text")).toHaveText("Migrate stored sessions");
  // The newest update, edited in place: done, added, removed.
  await step("t4", 3);
  await expect(updates).toHaveCount(2);
  await expect(updates.nth(1).locator(".progress-count")).toHaveText("2/5");
  await expect(updates.nth(1).locator(".progress-change__text")).toHaveText(["Tests for expired tokens", "Migrate stored sessions", "Update the auth docs"]);
  await expect(updates.nth(1).locator(".progress-change.is-removed .progress-change__text")).toHaveCSS("text-decoration-line", "line-through");
  // Edited in place, it says nothing of it.
  const newest = chat.locator(".message").filter({ has: page.getByRole("group", { name: "Progress update" }) }).last();
  await expect(newest.locator(".message__meta time")).toBeVisible();
  await expect(newest.locator(".message__meta")).not.toContainText("edited");
  await shot(page, "card-and-updates");
  // A card item no longer in the plan takes no reply.
  await expect(card.getByRole("button", { name: "Reply to Update the auth docs" })).toHaveCount(0);
  await expect(card.getByRole("button", { name: /^Reply to / })).toHaveCount(4);
  // Nor any of a replaced plan's.
  expect((await fetch(`${MOCK}/progress?topic=t4&plan=1&id=p-new`)).ok).toBe(true);
  await expect(card.getByRole("button", { name: /^Reply to / })).toHaveCount(0);
});

test("replying to an item quotes it in the composer and carries progress_item, one reference at a time", async ({ page }) => {
  const frames = sentFrames(page, ["send"]);
  await open(page, "#/topic/t4");
  await step("t4", 0);
  await step("t4", 1);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await chat.getByRole("button", { name: "Show Progress" }).click();
  await chat.locator(".working__plan").getByRole("button", { name: "Reply to Fix login token refresh" }).click();
  const quote = chat.locator(".composer__reply .reply-quote");
  await expect(quote).toContainText("Progress");
  await expect(quote).toContainText("Fix login token refresh");
  await expect(page.getByLabel("Message", { exact: true })).toBeFocused();
  await shot(page, "item-reply-composer");
  // Replying to a message takes its place.
  await chat.locator(".message--agent", { hasText: "Almost yours" }).first().dblclick();
  await expect(quote).not.toContainText("Fix login token refresh");
  await expect(quote).toContainText("Agent");
  // And the item takes the message's.
  await chat.getByRole("group", { name: "Progress", exact: true }).getByRole("button", { name: "Reply to Fix login token refresh" }).click();
  await expect(chat.locator(".composer__reply .reply-quote")).toHaveCount(1);
  await expect(quote).toContainText("Fix login token refresh");
  await page.getByLabel("Message", { exact: true }).fill("Did you also cover the expired-token case?");
  await page.keyboard.press("Enter");
  await expect(chat.locator(".composer__reply")).toHaveCount(0);
  await expect.poll(() => frames.length).toBe(1);
  expect(frames[0].progress_item).toEqual({ plan: "p-7f3a", item: "1" });
  expect(frames[0].reply_to).toBeUndefined();
  // The owner's message quotes the item, as a replied-to message.
  const mine = chat.locator(".message--owner", { hasText: "Did you also cover the expired-token case?" });
  await expect(mine.locator(".reply-quote")).toContainText("Fix login token refresh");
  await expect(mine.locator(".delivery, .receipt").first()).toBeVisible();
  await shot(page, "item-reply-sent");
});

test("a reply to an item no longer in the plan fails, as the server says", async ({ page }) => {
  await open(page, "#/topic/t4");
  await step("t4", 0);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await chat.getByRole("group", { name: "Progress", exact: true }).getByRole("button", { name: "Reply to Update the auth docs" }).click();
  // It went meanwhile, before the composer noticed.
  await step("t4", 1);
  await step("t4", 2);
  await step("t4", 3);
  await page.getByLabel("Message", { exact: true }).fill("Why drop the docs?");
  await page.keyboard.press("Enter");
  await expect(chat.locator(".message--owner", { hasText: "Why drop the docs?" })).toContainText("That Progress item is no longer in the plan");
});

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

test("a running turn's commentary is its Activity: Progress names only the plan", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const label = page.locator(".progress__label");
  await expect(page.locator(".message--agent", { hasText: "Here is my answer" })).toBeVisible({ timeout: 8000 });
  for (const text of await label.allTextContents()) expect(["Working", "Activity"]).toContain(text);
  await expect(label.filter({ hasText: "Progress" })).toHaveCount(0);
});
