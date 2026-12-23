// Scrolled up, the reader's place holds: nothing that arrives moves what shows. At the end, the chat follows, but leaves a
// request that waits for an answer where it is.
import { type Page, expect } from "@playwright/test";
import { MOCK, chatAtRest, open, settled, test, online } from "./helpers";

const item = (id: string, text: string, status: string) => ({ id, text, status });
const plan = {
  id: "p-hold",
  rev: 1,
  summary: { done: 0, total: 3, active: 1, pending: 2, blocked: 0, abandoned: 0, now: item("1", "Fix the retry race", "active"), next: item("2", "Tests for the lease timer", "pending") },
  phases: [{ name: "Release", items: [item("1", "Fix the retry race", "active"), item("2", "Tests for the lease timer", "pending"), item("3", "Ship it", "pending")] }],
};
const long = (n: number) => `Answer ${n}: ` + "The template docs have a theme integration section with the calls to make, but no reusable client code. ".repeat(3);

async function live(body: object): Promise<string> {
  const response = await fetch(`${MOCK}/live`, { method: "POST", body: JSON.stringify(body) });
  expect(response.ok).toBe(true);
  return response.text();
}

/** Checkout copy, running, with more rows than its window holds and the turn's Activity last. */
async function longChat(page: Page) {
  await open(page, "#/topic/t4");
  const ids: string[] = [];
  for (let i = 0; i < 80; i++) ids.push(await live({ message: { topic: "t4", from: i % 2 ? "agent" : "owner", ts: Date.now() - (100 - i) * 60_000, text: i % 2 ? long(i) : `Question ${i}?` } }));
  const activity = await live({ message: { topic: "t4", ts: Date.now() - 60_000, text: "Reproducing the flake first.", format: "progress" } });
  await fetch(`${MOCK}/state?topic=t4&state=running`);
  await page.reload();
  await online(page);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.getByText("Reproducing the flake first.")).toBeVisible();
  return { chat, ids, activity, scroller: chat.locator(".chat__scroll") };
}

/** Scrolls well up, as the reader does, and names a message in the middle of the screen. */
async function scrollUp(page: Page, scroller: ReturnType<Page["locator"]>) {
  await scroller.hover();
  for (let i = 0; i < 6; i++) await page.mouse.wheel(0, -600);
  await expect(page.getByRole("button", { name: "Jump to latest" })).toBeVisible();
  await chatAtRest(page);
  return scroller.evaluate((el) => {
    const top = el.getBoundingClientRect().top + el.clientHeight / 2;
    const rows = [...el.querySelectorAll("[data-message]")] as HTMLElement[];
    return rows.find((r) => r.getBoundingClientRect().bottom > top)!.dataset.message!;
  });
}

const placeOf = (page: Page, id: string) => page.locator(`[data-message="${id}"]`).evaluate((el) => el.getBoundingClientRect().top);

/** Two frames after `change` shows, the message is where it was. */
async function holds(page: Page, what: string, id: string, change: () => Promise<unknown>, shown: () => Promise<void>) {
  const before = await placeOf(page, id);
  await change();
  await shown();
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  expect(Math.abs((await placeOf(page, id)) - before), what).toBeLessThanOrEqual(1);
}

test("scrolled up, new messages, Activity edits, Progress cards and updates, and edits above leave what shows in place", async ({ page }) => {
  const { chat, ids, activity, scroller } = await longChat(page);
  const anchor = await scrollUp(page, scroller);
  const index = ids.indexOf(anchor);
  expect(index).toBeGreaterThan(30);
  const attached = (text: string | RegExp) => () => expect(chat.getByText(text).first()).toBeAttached();

  await holds(page, "a new message", anchor, () => live({ message: { topic: "t4", text: "A new reply arrived.\n\n" + long(900) } }), attached("A new reply arrived."));
  await holds(page, "an Activity edit", anchor, () => live({ edit: { id: activity, text: "Reproducing the flake first. It fails one run in five: the retry helper races the lease timer. Fixing that now." } }), attached("Fixing that now."));
  await holds(page, "a Progress card", anchor, () => live({ message: { topic: "t4", text: "Progress 0/3", format: "progress_card", progress: plan } }), attached("Fix the retry race"));
  await holds(
    page,
    "a Progress update",
    anchor,
    () => live({ message: { topic: "t4", text: "Progress 1/3 · ✓ Fix the retry race", format: "progress_update", progress_update: { plan: "p-hold", done: 1, total: 3, changes: [{ kind: "done", item: item("1", "Fix the retry race", "done") }] } } }),
    () => expect(chat.getByRole("group", { name: "Progress update" }).last()).toBeAttached(),
  );
  // As a busy Master chat gets them: the owner's from another device, a relay, an agent's send.
  await holds(page, "an owner message from elsewhere", anchor, () => live({ message: { topic: "t4", from: "owner", text: "A note from another device." } }), attached("A note from another device."));
  for (let i = 0; i < 5; i++) await holds(page, `burst ${i}`, anchor, () => live({ message: { topic: "t4", text: `Burst reply ${i}.` } }), attached(`Burst reply ${i}.`));
  // A message above what shows grows by several lines.
  const above = await scroller.evaluate((el) => {
    const top = el.getBoundingClientRect().top;
    const rows = [...el.querySelectorAll("[data-message]")] as HTMLElement[];
    return rows.filter((r) => r.getBoundingClientRect().height > 0 && r.getBoundingClientRect().bottom <= top).at(-1)!.dataset.message!;
  });
  expect(ids).toContain(above);
  await holds(page, "an edit above", anchor, () => live({ edit: { id: above, text: "Edited above.\n\n" + long(1).repeat(3) } }), attached("Edited above."));
  // The pinned strip comes and goes above the messages.
  await holds(page, "the pinned strip showing", anchor, () => live({ topic: "t4", pins: [{ page: "2026-10-31-weekly-plan", title: "Weekly plan", blob: "b-weekly" }] }), () => expect(chat.getByText("Weekly plan")).toBeVisible());
  await holds(page, "the pinned strip leaving", anchor, () => live({ topic: "t4", pins: [] }), () => expect(chat.getByText("Weekly plan")).toHaveCount(0));
  await expect(page.getByRole("button", { name: "Jump to latest" })).toBeVisible();
});

test("at the end, the chat follows what arrives", async ({ page }) => {
  const { chat, activity, scroller } = await longChat(page);
  const atEnd = () => scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  await expect.poll(atEnd).toBeLessThan(2);
  await live({ message: { topic: "t4", text: "A new reply arrived.\n\n" + long(900) } });
  await expect(chat.getByText("A new reply arrived.")).toBeVisible();
  await expect.poll(atEnd).toBeLessThan(2);
  await live({ edit: { id: activity, text: "Reproducing the flake first. " + long(901) + " " + long(902) } });
  await expect(chat.getByText("Answer 902:")).toBeVisible();
  await expect.poll(atEnd).toBeLessThan(2);
  await live({ message: { topic: "t4", text: "Progress 0/3", format: "progress_card", progress: plan } });
  await expect(chat.getByText("Ship it")).toBeVisible();
  await expect.poll(atEnd).toBeLessThan(2);
});

/** Asks for an approval in Checkout copy; its Allow once shows at the chat's end, which it says once it stands still. */
async function askAtEnd(scroller: ReturnType<Page["locator"]>, count: number) {
  await fetch(`${MOCK}/command-approval?topic=t4`);
  const cards = scroller.getByTestId("approval-card");
  await expect(cards).toHaveCount(count);
  const allow = cards.last().getByRole("button", { name: "Allow once" });
  await expect(allow).not.toHaveAttribute("aria-disabled");
  await expect(allow).toBeInViewport({ ratio: 1 });
  return allow;
}

test("a request in sight stays where it is as text grows below it and the window's size changes; a new one is shown, and once answered the chat follows again", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  const { chat, scroller } = await longChat(page);
  const atEnd = () => scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  const jump = page.getByRole("button", { name: "Jump to latest" });
  const top = async (allow: ReturnType<Page["locator"]>) => (await allow.boundingBox())!.y;
  /** Presses it where it stands, once it does: `click` may scroll the chat first. */
  const tap = async (button: ReturnType<Page["locator"]>) => {
    await chatAtRest(page);
    await expect(button).not.toHaveAttribute("aria-disabled");
    const box = (await button.boundingBox())!;
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  };
  let line = 0;
  /** Text streams in below: `leaves`, and that button stays where it is. */
  const grow = async (id: string, leaves?: ReturnType<Page["locator"]>) => {
    const before = leaves && (await top(leaves));
    for (let i = 0; i < 3; i++) {
      line++;
      await live({ edit: { id, text: Array.from({ length: line }, (_, n) => `Line ${n + 1} of it.`).join("\n\n") } });
      await expect(chat.getByText(`Line ${line} of it.`)).toBeAttached();
    }
    await settled(page);
    if (leaves) {
      expect(Math.abs((await top(leaves)) - before!)).toBeLessThanOrEqual(1);
      await expect(leaves).not.toHaveAttribute("aria-disabled");
    }
  };

  const first = await askAtEnd(scroller, 1);
  const reply = await live({ message: { topic: "t4", text: "Line 0." } });
  await expect(chat.getByText("Line 0.")).toBeAttached();
  await settled(page);
  await grow(reply, first);
  await expect(jump).toBeVisible();

  // A lower window, then a higher one: as far from the foot of the chat.
  const height = () => scroller.evaluate((el) => el.clientHeight);
  const overFoot = async () => (await scroller.boundingBox().then((box) => box!.y + box!.height)) - (await first.boundingBox().then((box) => box!.y + box!.height));
  const stood = await overFoot();
  for (const to of [800, 1000]) {
    const was = await height();
    await page.setViewportSize({ width: 1280, height: to });
    await expect.poll(height).not.toBe(was);
    await settled(page);
    expect(Math.abs((await overFoot()) - stood)).toBeLessThanOrEqual(1);
    await expect(first).toBeInViewport({ ratio: 1 });
  }
  await expect(first).not.toHaveAttribute("aria-disabled");
  await expect(jump).toBeVisible();

  // The reader goes to the end: once, and what grows after leaves the card again.
  await jump.click();
  await expect.poll(atEnd).toBeLessThan(2);
  await expect(jump).toHaveCount(0);
  await expect(first).not.toHaveAttribute("aria-disabled");
  await grow(reply, first);
  await expect(jump).toBeVisible();

  // Another request at the end is shown.
  const cards = scroller.getByTestId("approval-card");
  const second = await askAtEnd(scroller, 2);
  await expect.poll(atEnd).toBeLessThan(2);
  await expect(jump).toHaveCount(0);
  await tap(second);
  await expect(cards).toHaveCount(1);
  // The line of a turn that goes on comes and goes, and moves the card.
  const working = page.locator(".strip__text", { hasText: "Working" });
  await fetch(`${MOCK}/state?topic=t4&state=running`);
  await expect(working).toBeVisible();
  await fetch(`${MOCK}/state?topic=t4&state=approval`);
  await expect(working).toHaveCount(0);

  // Grown past the last one, answering it follows the end again.
  const more = await live({ message: { topic: "t4", text: "Line 0 again." } });
  await expect(chat.getByText("Line 0 again.")).toBeAttached();
  await expect(cards.getByRole("button", { name: "Allow once" })).toBeInViewport({ ratio: 1 });
  line = 0;
  const last = cards.getByRole("button", { name: "Allow once" });
  await expect(last).not.toHaveAttribute("aria-disabled");
  await live({ edit: { id: more, text: "It goes on.\n\n".repeat(6) } });
  await expect(jump).toBeVisible();
  await expect(last).not.toHaveAttribute("aria-disabled");
  await tap(last);
  await expect(cards).toHaveCount(0);
  await expect.poll(atEnd).toBeLessThan(2);
  await expect(jump).toHaveCount(0);
  await live({ message: { topic: "t4", text: long(903).repeat(2) } });
  await expect(chat.getByText("Answer 903:")).toBeVisible();
  await expect.poll(atEnd).toBeLessThan(2);
});

test("a tool call opened at the end grows where it stands however late its details come; one that cannot be read, or left for the end, leaves the chat following", async ({ page }) => {
  const { chat, scroller } = await longChat(page);
  const jump = page.getByRole("button", { name: "Jump to latest" });
  const call = chat.locator('.tool-call[data-tool-key="kr1"]').last();
  /** Opens the last message's call, answered later than a press holds the chat's place; how far its line moved. */
  const openLate = async (answer: string, shows: string) => {
    await fetch(`${MOCK}/tool-parts?topic=t4`);
    await fetch(`${MOCK}/tool-detail/set?key=kr1&${answer}`);
    await fetch(`${MOCK}/tool-detail/delay?ms=1500`);
    await page.reload();
    await online(page);
    await expect(call).toBeInViewport();
    await chatAtRest(page);
    await call.getByRole("button").click();
    await expect(call.getByText("Loading details…")).toBeVisible();
    const top = () => call.evaluate((el) => el.getBoundingClientRect().top);
    const before = await top();
    await expect(call).toContainText(shows);
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    return Math.abs((await top()) - before);
  };
  const output = Array.from({ length: 40 }, (_, i) => `line ${i}`).join("\n");
  expect(await openLate(`output=${encodeURIComponent(output)}`, "line 39")).toBeLessThanOrEqual(1);
  await expect(jump).toBeVisible();

  await openLate("absent", "Details unavailable");
  await live({ message: { topic: "t4", text: "Written after it opened." } });
  await expect(chat.getByText("Written after it opened.")).toBeInViewport();
  await expect(jump).toHaveCount(0);

  // Opened, then left for the end before its details come: they show above, out of sight.
  await fetch(`${MOCK}/tool-detail/set?key=kr1&output=${encodeURIComponent(output)}`);
  await live({ message: { topic: "t4", text: Array.from({ length: 16 }, (_, i) => long(950 + i)).join("\n\n") } });
  await page.reload();
  await online(page);
  await chatAtRest(page);
  await call.scrollIntoViewIfNeeded();
  await expect(jump).toBeVisible();
  await call.getByRole("button").click();
  await expect(call.getByText("Loading details…")).toBeVisible();
  await jump.click();
  await expect(call).not.toBeInViewport();
  await expect(call).toContainText("line 39");
  await chatAtRest(page);
  expect(await scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  await expect(jump).toHaveCount(0);
});

test("an open photo stays open as messages arrive, the owner's from elsewhere too", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.locator(".tile").first().click();
  const viewer = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(viewer).toBeVisible();
  for (let i = 0; i < 4; i++) await live({ message: { topic: "t5", from: i % 2 ? "agent" : "owner", text: `Arrival ${i}.` } });
  await expect(page.getByRole("main", { name: "Product photos" }).getByText("Arrival 3.")).toBeAttached();
  await expect(viewer).toBeVisible();
});
