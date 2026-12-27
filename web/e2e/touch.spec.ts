import { chatAtRest, frames, settled, steady, test, online, showHistory } from "./helpers";
// The web client on a phone's touch screen: swipe actions,
// pull to refresh, the calendar's day swipe, dragging pins, and the overview's pages.
import { type Locator, type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

/** Opens the app on fresh fixtures, as the main spec does. */
async function open(page: Page, route = "#/", prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }]));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`vendetta.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

/** Requests of one type the page sends from now on, as `{ type, action, ... }`. */
function sent(page: Page, type: string): Record<string, unknown>[] {
  const frames: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === type) frames.push(frame);
      } catch {
        // Binary frames are uploads.
      }
    }),
  );
  return frames;
}

const middle = (box: { x: number; y: number; width: number; height: number }) => ({ x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) });

/** Drags a finger from a point by an offset in ten moves, then lifts it; `still` holds it before it lifts, so it lets go of no speed. */
async function swipe(page: Page, from: { x: number; y: number }, dx: number, dy: number, still = 60) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [from] });
  for (let i = 1; i <= 10; i++) {
    await frames(page);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: from.x + (dx * i) / 10, y: from.y + (dy * i) / 10 }] });
  }
  if (still) await frames(page, Math.ceil(still / 16));
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
}

/** The middle of the part of an element on screen. */
async function shown(page: Page, target: Locator) {
  await expect(target).toBeVisible();
  await target.scrollIntoViewIfNeeded();
  // Clear of the tab bar floating over the list's end.
  const dock = await page.locator(".tabbar").boundingBox();
  const at = (await target.boundingBox())!;
  if (dock && at.y + at.height / 2 > dock.y - 8) await target.evaluate((el) => el.scrollIntoView({ block: "center" }));
  const box = (await target.boundingBox())!;
  const { height } = page.viewportSize()!;
  const top = Math.max(box.y, 0);
  const bottom = Math.min(box.y + box.height, height);
  return middle({ x: box.x, y: top, width: box.width, height: bottom - top });
}

/** Swipes across an element from the middle of its part on screen. */
async function swipeOn(page: Page, target: Locator, dx: number, dy = 0, still?: number) {
  await swipe(page, await shown(page, target), dx, dy, still);
}

test("a message swiped right stays put; a press held on it offers Reply", async ({ page }) => {
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent").last();
  const reply = page.locator(".composer__reply");
  await swipeOn(page, message.locator(".bubble"), 120, 0);
  await expect(reply).toHaveCount(0);
  await expect(message.locator(".message__stack")).not.toHaveAttribute("style");
  // Held still: its menu, with Reply.
  await swipeOn(page, message.locator(".bubble"), 0, 0, 800);
  await page.getByRole("menuitem", { name: "Reply" }).click();
  await expect(reply).toBeVisible();
});

const row = (page: Page, title: string) => page.locator(".sidebar .row", { hasText: title });
const actionsOf = (target: Locator) => target.locator(".swipe__action");

test("a chat row swiped right shows Read, and left Delete, Stop, Pin and More (the row's menu), as on iOS", async ({ page }) => {
  await open(page);
  const checkout = row(page, "Checkout copy");
  await expect(checkout.locator(".badge")).toHaveText("2");
  // Half open, the row rests on its actions; a tap elsewhere closes it.
  await swipeOn(page, checkout, 60);
  await expect(actionsOf(checkout)).toHaveText(["Read"]);
  await page.touchscreen.tap(200, 20);
  await expect(actionsOf(checkout)).toHaveCount(0);
  await swipeOn(page, checkout, -160);
  await expect(actionsOf(checkout)).toHaveText(["Delete", "Stop", "Pin", "More"]);
  // The first is at the screen's edge.
  const boxes = await actionsOf(checkout).evaluateAll((els) => els.map((el) => el.getBoundingClientRect().right));
  expect(boxes[0]).toBeGreaterThan(boxes[1]);
  // A tap on the open row closes it, and opens nothing.
  const title = middle((await checkout.locator(".row__title").boundingBox())!);
  await page.touchscreen.tap(title.x, title.y);
  await expect(actionsOf(checkout)).toHaveCount(0);
  await expect(page).toHaveURL(/#\/$/);
  // Swiped most of the way across, a row runs its first action: Read on the right.
  await swipeOn(page, checkout, 300);
  await expect(checkout.locator(".badge")).toHaveCount(0);
  // And Delete on the left, which asks first.
  const right = await shown(page, checkout);
  await swipe(page, { x: 380, y: right.y }, -360, 0);
  await expect(page.getByRole("dialog")).toContainText("Delete");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  // Master has no Delete; an ended agent no Stop.
  const master = row(page, "Master");
  await swipeOn(page, master, -160);
  await expect(actionsOf(master)).not.toContainText(["Delete"]);
  await expect(actionsOf(master).first()).toHaveText("Stop");
});

test("a mouse drag never swipes a row; it keeps its menus", async ({ page }) => {
  await open(page);
  const checkout = row(page, "Checkout copy");
  const at = await shown(page, checkout);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x - 180, at.y, { steps: 8 });
  await page.mouse.up();
  await expect(actionsOf(checkout)).toHaveCount(0);
  await expect(checkout).not.toHaveAttribute("style", /translate/);
});

test("a history row swiped left shows Resume, Delete, and Keep for an ended conversation", async ({ page }) => {
  await open(page);
  await showHistory(page);
  const seed = page.locator(".sidebar .row--history", { hasText: "Flaky test triage" });
  await swipeOn(page, seed, -200);
  await expect(actionsOf(seed)).toHaveText(["Resume", "Delete", "Keep"]);
  await actionsOf(seed).filter({ hasText: "Keep" }).click();
  await expect(seed.getByRole("img", { name: "Kept" })).toBeVisible();
  await swipeOn(page, seed, -200);
  await expect(actionsOf(seed).last()).toHaveText("Don't keep");
  await actionsOf(seed).first().click();
  await expect(page.getByRole("dialog")).toContainText("Resume");
});

test("a task swiped right is done, and one swiped left sleeps until tomorrow", async ({ page }) => {
  await open(page, "#/tasks");
  const task = (title: string) => page.locator(".task", { hasText: title });
  await swipeOn(page, task("Call the accountant"), -160);
  await expect(actionsOf(task("Call the accountant"))).toHaveText(["Tomorrow"]);
  await actionsOf(task("Call the accountant")).click();
  await expect(page.locator(".task-section", { hasText: "Snoozed" }).locator(".task", { hasText: "Call the accountant" })).toBeVisible();
  await swipeOn(page, task("Read the Bun 2 changelog"), 300);
  await expect(page.locator(".task-section", { hasText: "Done" }).locator(".task", { hasText: "Read the Bun 2 changelog" })).toBeVisible();
});

/** Pulls a list down from a point near its top by `dy`, then lets go. */
async function pull(page: Page, list: Locator, dy: number) {
  const box = (await list.boundingBox())!;
  await swipe(page, { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + 30) }, 0, dy);
}

test("pulling the lists, Tasks, Schedules, and History down from the top refreshes them; a short pull does not", async ({ page }) => {
  const history = sent(page, "agents");
  const tasks = sent(page, "tasks");
  const schedules = sent(page, "schedule");
  await open(page);
  const list = page.locator(".sidebar__list");
  // The chat list shows its refresh and puts it away.
  await pull(page, list, 200);
  await expect(list.getByRole("status", { name: "Refreshing" })).toBeVisible();
  await expect(list.getByRole("status", { name: "Refreshing" })).toHaveCount(0);
  // The history rereads.
  await showHistory(page);
  await expect(list.locator(".row--history").first()).toBeVisible();
  const reads = () => history.filter((f) => f.action === "history").length;
  await steady(reads);
  const before = reads();
  await pull(page, list, 60);
  await settled(page);
  expect(reads()).toBe(before);
  await pull(page, list, 200);
  await expect.poll(reads).toBe(before + 1);

  await page.getByRole("button", { name: "Tasks" }).click();
  const body = page.locator(".screen--tasks .screen__body");
  await expect(body.locator(".task").first()).toBeVisible();
  await steady(() => tasks.length);
  const taskReads = tasks.length;
  await pull(page, body, 200);
  await expect(body.getByRole("status", { name: "Refreshing" })).toBeVisible();
  await expect.poll(() => tasks.length).toBe(taskReads + 1);

  await page.goto("/#/schedules");
  const column = page.locator(".schedules");
  await expect(column.locator(".schedule-row").first()).toBeVisible();
  const lists = () => schedules.filter((f) => f.action === "list").length;
  await steady(lists);
  const listed = lists();
  await pull(page, column, 200);
  await expect.poll(lists).toBe(listed + 1);
});

test("swiping the calendar left shows the next day, right the one before; a vertical swipe scrolls it", async ({ page }) => {
  await open(page, "#/tasks", { tasksCalendar: "true" });
  const month = page.locator(".week-strip__day.is-on .week-strip__num");
  await expect(month).toHaveCount(1);
  const today = Number(await month.textContent());
  const calendar = page.locator(".calendar__timeline");
  // Tomorrow in the tasks' zone, which the calendar goes by, not this machine's.
  const zone = (await page.locator(".calendar__zone").textContent())!;
  const next = Number(new Intl.DateTimeFormat("en", { day: "numeric", timeZone: zone }).format(new Date(Date.now() + 86_400_000)));
  await swipeOn(page, calendar, -150, 10);
  await expect(month).toHaveText(String(next));
  await swipeOn(page, calendar, 150, -10);
  await expect(month).toHaveText(String(today));
  await swipeOn(page, calendar, 40, 200);
  await expect(month).toHaveText(String(today));
});

test("a finger drags a pin by its grip to a new place", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/pinned`, { method: "POST", body: JSON.stringify({ projects: ["alpha", "beta", "gamma"] }) });
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Edit pins" }).click();
  const names = page.getByRole("dialog").locator(".pins__name");
  await expect(names).toHaveText(["alpha", "beta", "gamma"]);
  const grip = page.getByRole("dialog").locator(".reorder-grip").first();
  await expect(grip).toBeVisible();
  // On a phone the pins come up as a sheet: it has risen before a finger takes a grip.
  await expect.poll(() => page.getByRole("dialog").evaluate((d) => d.getAnimations().length)).toBe(0);
  const from = middle((await grip.boundingBox())!);
  const height = (await page.getByRole("dialog").locator(".pins__item").first().boundingBox())!.height;
  await swipe(page, from, 0, Math.round(height * 2.2));
  await expect(names).toHaveText(["beta", "gamma", "alpha"]);
  // The worker keeps the order, for every device.
  await expect.poll(async () => (await (await fetch(`${MOCK}/pinned`)).json()).projects).toEqual(["beta", "gamma", "alpha"]);
});

test("on a phone the Overview's lanes are pages a finger swipes between, the tab's underline following", async ({ page }) => {
  await open(page, "#/p/dashboard/overview");
  const overview = page.getByRole("main", { name: "Overview" });
  const tabs = overview.getByRole("tablist", { name: "Lanes" });
  await expect(tabs.getByRole("tab", { name: /Needs you/ })).toHaveAttribute("aria-selected", "true");
  const needs = overview.getByRole("tabpanel", { name: "Needs you" });
  await expect(needs.getByRole("group").first()).toBeInViewport();
  const line = () => overview.locator(".dash-tabs__line").evaluate((el) => el.getBoundingClientRect().left);
  const before = await line();
  // A swipe left shows Working; one right comes back.
  const at = middle((await needs.boundingBox())!);
  await swipe(page, { x: at.x + 120, y: at.y }, -240, 0, 0);
  await expect(tabs.getByRole("tab", { name: /Working/ })).toHaveAttribute("aria-selected", "true");
  await expect(overview.getByRole("tabpanel", { name: "Working" }).getByRole("group").first()).toBeInViewport();
  await expect.poll(line).toBeGreaterThan(before + 60);
  await swipe(page, { x: at.x - 120, y: at.y }, 240, 0, 0);
  await expect(tabs.getByRole("tab", { name: /Needs you/ })).toHaveAttribute("aria-selected", "true");
  // A tap on a card opens its chat.
  await needs.getByRole("group", { name: "Release notes" }).locator(".dash-card__title").tap();
  await expect(page).toHaveURL(/#\/topic\/t3$/);
});

test("the Master's history row offers no Keep when swiped, as its menu does not", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/master-history`);
  await showHistory(page);
  await page.locator(".sidebar__list").evaluate((el) => el.scrollTo({ top: 0 }));
  const masterRow = page.locator(".sidebar .row--history").filter({ has: page.locator(".row__title", { hasText: /^Master$/ }) });
  await pull(page, page.locator(".sidebar__list"), 200);
  await expect(masterRow).toBeVisible();
  await swipeOn(page, masterRow, -160);
  await expect(actionsOf(masterRow)).toHaveCount(0);
  // Another live agent's row still offers it.
  const coach = page.locator(".sidebar .row--history", { hasText: "Training coach" });
  await swipeOn(page, coach, -160);
  await expect(actionsOf(coach)).toHaveText(["Keep"]);
});

test("pulling a project's page down rereads its history", async ({ page }) => {
  const history = sent(page, "agents");
  await open(page, "#/project/vendetta");
  const body = page.locator(".screen__body", { has: page.locator(".project-page") });
  await expect(body).toBeVisible();
  const reads = () => history.filter((f) => f.action === "history").length;
  await steady(reads);
  const before = reads();
  await pull(page, body, 200);
  await expect(body.getByRole("status", { name: "Refreshing" })).toBeVisible();
  await expect.poll(reads).toBe(before + 1);
});

test("pulling a chat up past its newest message refreshes it, as on iOS; a short pull does not", async ({ page }) => {
  await open(page, "#/topic/t4");
  const scroll = page.locator(".chat__scroll");
  await expect(page.getByRole("main", { name: "Checkout copy" }).locator(".message").first()).toBeVisible();
  await chatAtRest(page);
  await fetch(`${MOCK}/missed?topic=t4&text=${encodeURIComponent("The reply that got lost")}`);
  const box = (await scroll.boundingBox())!;
  const from = { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height - 40) };
  // Short of the ring's full turn: nothing happens.
  await swipe(page, from, 0, -120);
  await settled(page);
  await expect(page.locator(".pull-up--pill")).toHaveCount(0);
  await expect(page.getByRole("main", { name: "Checkout copy" }).getByText("The reply that got lost")).toHaveCount(0);
  await swipe(page, from, 0, -260);
  await expect(page.locator(".pull-up--pill")).toHaveText(/Refreshing|Up to date/);
  await expect(page.locator(".pull-up--pill")).toHaveText("Up to date");
  await expect(page.getByRole("main", { name: "Checkout copy" }).getByText("The reply that got lost")).toBeVisible();
  await expect(page.locator(".pull-up--pill")).toHaveCount(0);
});


test("More among a row's swipe actions opens its menu, with Snooze and Settle", async ({ page }) => {
  await open(page);
  const checkout = row(page, "Checkout copy");
  await swipeOn(page, checkout, -160);
  await checkout.locator(".swipe__action", { hasText: "More" }).click();
  await expect(page.getByRole("menuitem", { name: /^Snooze/ })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Settle" })).toBeVisible();
});
