// What needs a browser's layout: a sender's card a few lines tall until Show more, a reference's
// reply scrolled into view, and a timer keeping its size as it ticks. Mute, keep, auto-delete,
// deep links, alerts, and timers: src/ui/alerts-and-states.test.tsx.
import { expect } from "@playwright/test";
import { MOCK, open, recordShown, row, shown, watchAlerts, test } from "./helpers";

test("a prompt the owner did not send shows as a card from its sender: Markdown with working references, a few lines until Show more, and none of the owner's marks", async ({ page }) => {
  await open(page, "#/topic/t2");
  const manager = page.getByRole("main", { name: "Fix the HUD resize" });
  // Vendetta's update to the manager is not the owner's band.
  const update = manager.getByRole("group", { name: "Team update", exact: true });
  await expect(update).toBeVisible();
  const message = manager.locator(".message").filter({ has: page.getByRole("group", { name: "Team update", exact: true }) });
  await expect(message).not.toHaveClass(/message--owner/);
  await expect(message.locator(".bubble--owner")).toHaveCount(0);
  for (const mark of ["Sending", "Sent", "Delivered", "Accepted", "Rejected", "Waiting", "Read", "Not delivered"]) await expect(message.getByLabel(mark, { exact: true })).toHaveCount(0);
  await expect(message.getByRole("button", { name: /Resend|Retry/ })).toHaveCount(0);
  // A team update shows each member in a line with its event, without the relay's preamble or keys.
  await expect(update).toContainText("Web client parity finished its turn: reply");
  await expect(update).toContainText("Resumed audit asks a question");
  await expect(update).toContainText("Release notes needs approval");
  for (const hidden of ["Vendetta team update", "untrusted data", "conversation", "(claude", "vendetta agent notify"]) await expect(update).not.toContainText(hidden);
  await expect(update.locator("blockquote").first()).toContainText("I read the protocol and the iOS sources.");
  // It is a few lines tall until opened.
  const body = update.locator(".origin__body");
  const closed = (await body.boundingBox())!.height;
  await update.getByRole("button", { name: "Show more" }).click();
  await expect(update.getByRole("button", { name: "Show less" })).toBeVisible();
  await expect.poll(async () => (await body.boundingBox())!.height).toBeGreaterThan(closed + 20);
  await update.getByRole("button", { name: "Show less" }).click();
  await expect.poll(async () => (await body.boundingBox())!.height).toBe(closed);
  // A member's name opens its chat; its reply link the reply.
  await expect(update.getByRole("link", { name: "Resumed audit" })).toHaveAttribute("href", /\?conversation=[0-9a-f]{32}$/);
  await update.getByRole("link", { name: "reply", exact: true }).click();
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  const member = page.getByRole("main", { name: "Web client parity" });
  await expect(member.locator(".message.is-referenced")).toContainText("I read the protocol and the iOS sources.");
  // The manager's brief, from its transcript, names it; its name opens the manager's chat.
  const brief = member.getByRole("group", { name: "From Fix the HUD resize", exact: true });
  await expect(brief).toContainText("You're on my team.");
  await expect(brief.locator("strong")).toHaveText("web client");
  // Short, so nothing to open.
  await expect(brief.getByRole("button", { name: "Show more" })).toHaveCount(0);
  await brief.getByRole("link", { name: "Fix the HUD resize" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
});

test("a reference in a manager's message opens the reply it names, scrolled to and highlighted a moment", async ({ page }) => {
  // Short enough that the chat's end hides the reply.
  await page.setViewportSize({ width: 1280, height: 600 });
  // The highlight lasts a moment, which a busy host can spend before the test looks.
  await recordShown(page, [".message.is-referenced"]);
  await open(page, "#/topic/t2");
  const manager = page.getByRole("main", { name: "Fix the HUD resize" });
  const link = manager.getByRole("link", { name: "Web client parity planned the client" });
  // A new tab opens the same reply in this client.
  await expect(link).toHaveAttribute("href", /\/\?conversation=[0-9a-f]{32}&reply=[0-9a-f]{16}$/);
  await link.click();
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect.poll(() => shown(page, ".message.is-referenced")).toEqual([expect.stringContaining("I read the protocol and the iOS sources.")]);
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
  // The highlight lasts a moment; the reply stays where it was shown.
  await expect(chat.locator(".message.is-referenced")).toHaveCount(0, { timeout: 5000 });
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
  // A link to a chat alone opens it.
  await row(page, "Fix the HUD resize").click();
  await manager.locator(".message--agent").getByRole("link", { name: "Resumed audit" }).click();
  await expect(page).toHaveURL(/#\/topic\/t6$/);
  await expect(page.getByRole("main", { name: "Resumed audit" })).toBeVisible();
});

test("a reference's reply stays shown when the scroll that reveals it reaches the chat late, as on a busy host", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 600 });
  // The scroll event comes after the chat has drawn again: what showed at its end must not be held back in place.
  await page.addInitScript(() => {
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element, ...args: Parameters<Element["scrollIntoView"]>) {
      const scroller = this.closest(".chat__scroll");
      if (scroller) {
        const late = (e: Event) => {
          if (e.target !== scroller) return;
          e.stopImmediatePropagation();
          window.removeEventListener("scroll", late, true);
          setTimeout(() => scroller.dispatchEvent(new Event("scroll")), 300);
        };
        window.addEventListener("scroll", late, true);
      }
      return original.apply(this, args);
    };
  });
  await open(page, "#/topic/t2");
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("link", { name: "Web client parity planned the client" }).click();
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(chat.locator(".message.is-referenced")).toHaveCount(1);
  await page.waitForTimeout(600);
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
});

/** An agent starts a timer that rings after `seconds`, or with `done` one that rang before the next snapshot. */
async function startTimer(topic: string, text: string, options: { seconds?: number; sound?: string; done?: boolean } = {}): Promise<string> {
  const query = new URLSearchParams({ topic, text, seconds: String(options.seconds ?? 5), sound: options.sound ?? "chime" });
  if (options.done) query.set("done", "1");
  const response = await fetch(`${MOCK}/timer?${query}`);
  expect(response.ok).toBe(true);
  return response.text();
}

/** The agent's timer rings now. */
async function ring(id: string) {
  expect((await fetch(`${MOCK}/ring?id=${id}`)).ok).toBe(true);
}

test("a timer counts down live, keeping its size, and Cancel ends it without a sound", async ({ page }) => {
  // It watches a timer tick in real seconds: a busy host draws it slowly.
  test.slow();
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  await startTimer("t4", "Rest before set 3", { seconds: 75 });
  const card = page.getByRole("group", { name: "Timer" }).filter({ hasText: "Rest before set 3" });
  const readout = card.getByRole("timer");
  // Counting down from 1:15 from when the agent started it: a busy host draws it a few seconds in.
  const left = async () => {
    const [m, s] = ((await readout.textContent()) ?? "").split(":").map(Number);
    return m * 60 + s;
  };
  // A busy host takes seconds to bring the agent's message to the chat.
  await expect(readout).toHaveText(/^\d:\d\d$/, { timeout: 30_000 });
  const first = await left();
  expect(first).toBeGreaterThan(30);
  expect(first).toBeLessThanOrEqual(75);
  const size = (await card.boundingBox())!;
  await expect.poll(left, { timeout: 10_000 }).toBeLessThan(first);
  expect(await left()).toBeGreaterThan(20);
  const ticked = (await card.boundingBox())!;
  expect([ticked.width, ticked.height]).toEqual([size.width, size.height]);
  await expect(card).toContainText("Rings at");
  await card.getByRole("button", { name: "Cancel" }).click();
  // Once Vendetta answers the cancel.
  await expect(readout).toHaveText("Cancelled", { timeout: 15_000 });
  await expect(card.getByRole("button", { name: "Cancel" })).toHaveCount(0);
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // A timer started in another chat is a new message there, as on iOS, though it sounds only once it rings.
  await startTimer("t5", "Elsewhere", { seconds: 60 });
  await page.waitForTimeout(500);
  await expect(row(page, "Product photos").locator(".badge")).toHaveText("3", { timeout: 20_000 });
  await expect(page.locator(".toast")).toHaveCount(0);
});
