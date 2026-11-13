// The web client on a phone's touch screen: swipe to reply, swipe actions,
// pull to refresh, the calendar's day swipe, dragging pins, and the board.
import { type Locator, type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

/** Opens the app on fresh fixtures, as the main spec does. */
async function open(page: Page, route = "#/", prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`muxscope.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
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
    await page.waitForTimeout(16);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: from.x + (dx * i) / 10, y: from.y + (dy * i) / 10 }] });
  }
  if (still) await page.waitForTimeout(still);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
}

/** The middle of the part of an element on screen. */
async function shown(page: Page, target: Locator) {
  await expect(target).toBeVisible();
  await target.scrollIntoViewIfNeeded();
  // Clear of the dock floating over the list's end.
  const dock = await page.locator(".dock").boundingBox();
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

test("swiping a message right past 60 replies to it; a shorter, slanted, or mouse drag does not", async ({ page }) => {
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent").last();
  const reply = page.locator(".composer__reply");
  await swipeOn(page, message.locator(".bubble"), 45);
  await expect(reply).toHaveCount(0);
  await swipeOn(page, message.locator(".bubble"), 100, 50);
  await expect(reply).toHaveCount(0);
  // A mouse drags no reply.
  const at = await shown(page, message.locator(".bubble"));
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + 120, at.y, { steps: 6 });
  await page.mouse.up();
  await expect(reply).toHaveCount(0);
  await swipeOn(page, message.locator(".bubble"), 90, 10);
  await expect(reply).toBeVisible();
  // The message settles back where it was.
  await expect(message.locator(".message__stack")).not.toHaveAttribute("style", /translate/);
});

const row = (page: Page, title: string) => page.locator(".sidebar .row", { hasText: title });
const actionsOf = (target: Locator) => target.locator(".swipe__action");

test("a chat row swiped right shows Read, and left Delete, Stop, Pin, and Voice Note, as on iOS", async ({ page }) => {
  await open(page);
  const checkout = row(page, "Checkout copy");
  await expect(checkout.locator(".badge")).toHaveText("2");
  // Half open, the row rests on its actions; a tap elsewhere closes it.
  await swipeOn(page, checkout, 60);
  await expect(actionsOf(checkout)).toHaveText(["Read"]);
  await page.touchscreen.tap(200, 20);
  await expect(actionsOf(checkout)).toHaveCount(0);
  await swipeOn(page, checkout, -160);
  await expect(actionsOf(checkout)).toHaveText(["Delete", "Stop", "Pin", "Voice Note"]);
  // The first is at the screen's edge.
  const boxes = await actionsOf(checkout).evaluateAll((els) => els.map((el) => el.getBoundingClientRect().right));
  expect(boxes[0]).toBeGreaterThan(boxes[1]);
  await actionsOf(checkout).filter({ hasText: "Pin" }).click();
  await expect(checkout.locator(".row__pin")).toBeVisible();
  await expect(actionsOf(checkout)).toHaveCount(0);
  // A tap on the open row closes it, and opens nothing.
  await swipeOn(page, checkout, -160);
  await expect(actionsOf(checkout).filter({ hasText: "Unpin" })).toBeVisible();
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
  await page.getByRole("radio", { name: "History" }).click();
  const seed = page.locator(".sidebar .row--history", { hasText: "Flaky test triage" });
  await swipeOn(page, seed, -200);
  await expect(actionsOf(seed)).toHaveText(["Resume", "Delete", "Keep"]);
  await actionsOf(seed).filter({ hasText: "Keep" }).click();
  await expect(seed.locator(".row__kept")).toBeVisible();
  await swipeOn(page, seed, -200);
  await expect(actionsOf(seed).last()).toHaveText("Don’t Keep");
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
  await page.getByRole("radio", { name: "History" }).click();
  await expect(list.locator(".row--history").first()).toBeVisible();
  await page.waitForTimeout(500);
  const reads = () => history.filter((f) => f.action === "history").length;
  const before = reads();
  await pull(page, list, 60);
  await page.waitForTimeout(700);
  expect(reads()).toBe(before);
  await pull(page, list, 200);
  await expect.poll(reads).toBe(before + 1);

  await page.getByRole("button", { name: "Tasks" }).click();
  const body = page.locator(".screen--tasks .screen__body");
  await expect(body.locator(".task").first()).toBeVisible();
  await page.waitForTimeout(500);
  const taskReads = tasks.length;
  await pull(page, body, 200);
  await expect(body.getByRole("status", { name: "Refreshing" })).toBeVisible();
  await expect.poll(() => tasks.length).toBe(taskReads + 1);

  await page.goto("/#/schedules");
  const column = page.locator(".schedules");
  await expect(column.locator(".worker")).toBeVisible();
  await page.waitForTimeout(500);
  const lists = () => schedules.filter((f) => f.action === "list").length;
  const listed = lists();
  await pull(page, column, 200);
  await expect.poll(lists).toBe(listed + 1);
});

test("swiping the calendar left shows the next day, right the one before; a vertical swipe scrolls it", async ({ page }) => {
  await open(page, "#/tasks", { tasksCalendar: "true" });
  const month = page.locator(".calendar__head .calendar__date");
  await expect(month).toHaveCount(1);
  const today = Number(await month.textContent());
  const calendar = page.locator(".calendar__timeline");
  const next = new Date(Date.now() + 86_400_000).getDate();
  await swipeOn(page, calendar, -150, 10);
  await expect(month).toHaveText(String(next));
  await swipeOn(page, calendar, 150, -10);
  await expect(month).toHaveText(String(today));
  await swipeOn(page, calendar, 40, 200);
  await expect(month).toHaveText(String(today));
});

test("a finger drags a pin by its grip to a new place", async ({ page }) => {
  await open(page, "#/", { pins: JSON.stringify({ projects: [], chats: ["t4", "t5", "t7"] }) });
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Edit pins" }).click();
  const names = page.getByRole("dialog").locator(".pins__name");
  await expect(names).toHaveText(["Checkout copy", "Product photos", "Training coach"]);
  const grip = page.getByRole("dialog").locator(".reorder-grip").first();
  await expect(grip).toBeVisible();
  // On a phone the pins come up as a sheet: it has risen before a finger takes a grip.
  await expect.poll(() => page.getByRole("dialog").evaluate((d) => d.getAnimations().length)).toBe(0);
  const from = middle((await grip.boundingBox())!);
  const height = (await page.getByRole("dialog").locator(".pins__item").first().boundingBox())!.height;
  await swipe(page, from, 0, Math.round(height * 2.2));
  await expect(names).toHaveText(["Product photos", "Training coach", "Checkout copy"]);
  expect(JSON.parse((await page.evaluate(() => localStorage.getItem("muxscope.pins")))!).chats).toEqual(["t5", "t7", "t4"]);
});

test("on a phone the Overview is the board, its lists a named button away in a sheet", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Overview" }).click();
  const board = page.getByRole("main", { name: "Overview" });
  await expect(board.locator(".canvas__stage")).toBeVisible();
  await expect(board.getByRole("group", { name: "Checkout copy", exact: true })).toBeAttached();
  const lists = board.getByRole("button", { name: /^Lists/ });
  await expect(lists).toBeVisible();
  // It counts what needs the owner.
  await expect(lists.locator(".lists-button__count")).not.toHaveText("");
  await lists.click();
  const sheet = page.getByRole("dialog", { name: "Overview lists" });
  await expect(sheet.getByRole("region", { name: "Needs you" })).toBeVisible();
  await expect(sheet.getByRole("region", { name: "Working" })).toBeVisible();
  // Done puts it away; so does dragging its top down.
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(sheet).toHaveCount(0);
  await lists.click();
  await expect(sheet).toBeVisible();
  // Once it has risen.
  await page.waitForTimeout(500);
  const head = middle((await sheet.locator(".lists-sheet__head").boundingBox())!);
  await swipe(page, { x: head.x - 100, y: head.y }, 0, 150);
  await expect(sheet).toHaveCount(0);
  // Dragged up, it rises; an agent opened from it shows its chat.
  await lists.click();
  await page.waitForTimeout(500);
  const short = (await sheet.boundingBox())!.height;
  await swipe(page, { x: head.x - 100, y: (await sheet.locator(".lists-sheet__head").boundingBox())!.y + 20 }, 0, -150);
  await expect.poll(async () => (await sheet.boundingBox())!.height).toBeGreaterThan(short + 100);
  await sheet.getByRole("region", { name: "Needs you" }).getByRole("link").first().click();
  await expect(page).toHaveURL(/#\/topic\//);
  await expect(sheet).toHaveCount(0);
});

test("two fingers pinch the board's zoom", async ({ page }) => {
  await open(page, "#/overview");
  const zoom = page.locator(".canvas__zoom");
  await expect(zoom).toBeVisible();
  const before = Number((await zoom.getAttribute("aria-label"))!.match(/(\d+)%/)![1]);
  const stage = (await page.locator(".canvas__stage").boundingBox())!;
  const c = { x: Math.round(stage.x + stage.width / 2), y: Math.round(stage.y + stage.height / 2) };
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: c.x - 30, y: c.y, id: 1 }, { x: c.x + 30, y: c.y, id: 2 }] });
  for (let i = 1; i <= 10; i++) {
    await page.waitForTimeout(16);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: c.x - 30 - 6 * i, y: c.y, id: 1 }, { x: c.x + 30 + 6 * i, y: c.y, id: 2 }] });
  }
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
  await expect.poll(async () => Number((await zoom.getAttribute("aria-label"))!.match(/(\d+)%/)![1])).toBeGreaterThan(before * 1.5);
});

test("the Master's history row offers no Keep when swiped, as its menu does not", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/master-history`);
  await page.getByRole("radio", { name: "History" }).click();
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
  await open(page, "#/project/muxscope");
  const body = page.locator(".screen__body", { has: page.locator(".project-page") });
  await expect(body).toBeVisible();
  await page.waitForTimeout(500);
  const reads = () => history.filter((f) => f.action === "history").length;
  const before = reads();
  await pull(page, body, 200);
  await expect(body.getByRole("status", { name: "Refreshing" })).toBeVisible();
  await expect.poll(reads).toBe(before + 1);
});

test("pulling a chat up past its newest message refreshes it, as on iOS; a short pull does not", async ({ page }) => {
  await open(page, "#/topic/t4");
  const scroll = page.locator(".chat__scroll");
  await expect(page.getByRole("main", { name: "Checkout copy" }).locator(".message").first()).toBeVisible();
  await page.waitForTimeout(500);
  await fetch(`${MOCK}/missed?topic=t4&text=${encodeURIComponent("The reply that got lost")}`);
  const box = (await scroll.boundingBox())!;
  const from = { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height - 40) };
  // Short of the ring's full turn: nothing happens.
  await swipe(page, from, 0, -120);
  await page.waitForTimeout(700);
  await expect(page.locator(".pull-up--pill")).toHaveCount(0);
  await expect(page.getByRole("main", { name: "Checkout copy" }).getByText("The reply that got lost")).toHaveCount(0);
  await swipe(page, from, 0, -260);
  await expect(page.locator(".pull-up--pill")).toHaveText(/Refreshing|Up to date/);
  await expect(page.locator(".pull-up--pill")).toHaveText("Up to date");
  await expect(page.getByRole("main", { name: "Checkout copy" }).getByText("The reply that got lost")).toBeVisible();
  await expect(page.locator(".pull-up--pill")).toHaveCount(0);
});

/** The board's zoom, from its transform. */
const boardZoom = (page: Page) => page.locator(".canvas__board").evaluate((b) => Number(/scale\(([-\d.]+)\)/.exec((b as HTMLElement).style.transform)![1]));

/** Waits for the board's camera to stop moving. */
async function boardSettled(page: Page) {
  let last = "";
  await expect
    .poll(async () => {
      const now = await page.locator(".canvas__board").evaluate((b) => (b as HTMLElement).style.transform);
      const still = !!now && now === last;
      last = now;
      return still;
    }, { intervals: [150] })
    .toBe(true);
}

/** One finger's tap, through the touch screen, as a phone sends it. */
async function fingerTap(page: Page, at: { x: number; y: number }) {
  await page.touchscreen.tap(at.x, at.y);
}

test("on the board a tap brings a window close to read, a double tap zooms in twice as close, and two fingers' tap zooms out, as on iOS", async ({ page }) => {
  await open(page, "#/overview");
  await expect(page.locator(".canvas__zoom")).toBeVisible();
  await boardSettled(page);
  const fitted = await boardZoom(page);
  const window = page.locator('[data-window="k-t4"]');
  // A point on the window's screen that nothing covers.
  const on = await window.evaluate((el) => {
    const r = el.getBoundingClientRect();
    for (let y = r.top + 30; y < r.bottom; y += 10) for (let x = r.left + 10; x < r.right; x += 10) {
      const hit = document.elementFromPoint(x, y);
      if (hit && el.contains(hit) && hit.closest(".canvas-window__body")) return { x: Math.round(x), y: Math.round(y) };
    }
    return undefined;
  });
  expect(on).toBeTruthy();
  await fingerTap(page, on!);
  await expect(window).toHaveClass(/is-selected/);
  // The prompt box docks under the board, and the window comes close, as wide as the board less its margins.
  await expect(page.getByRole("group", { name: "Prompt Checkout copy" })).toBeVisible();
  await expect.poll(() => boardZoom(page)).not.toBe(fitted);
  await boardSettled(page);
  const viewport = (await page.locator(".canvas__viewport").boundingBox())!;
  const box = (await window.boundingBox())!;
  expect(Math.abs(box.x + box.width / 2 - (viewport.x + viewport.width / 2))).toBeLessThanOrEqual(2);
  expect(box.width).toBeLessThanOrEqual(viewport.width - 30);
  expect(box.width).toBeGreaterThan(viewport.width - 40);
  // A double tap zooms in twice as close where the finger is, and opens no chat.
  const before = await boardZoom(page);
  const spot = { x: Math.round(viewport.x + viewport.width / 2), y: Math.round(viewport.y + 120) };
  await fingerTap(page, spot);
  await page.waitForTimeout(80);
  await fingerTap(page, spot);
  await expect.poll(() => boardZoom(page)).toBeCloseTo(Math.min(2, before * 2), 2);
  await expect(page).toHaveURL(/#\/overview$/);
  await boardSettled(page);
  // Two fingers tapped together zoom out by half.
  const close = await boardZoom(page);
  const cdp = await page.context().newCDPSession(page);
  const c = { x: Math.round(viewport.x + viewport.width / 2), y: Math.round(viewport.y + viewport.height / 2) };
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: c.x - 30, y: c.y, id: 1 }, { x: c.x + 30, y: c.y, id: 2 }] });
  await page.waitForTimeout(60);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
  await expect.poll(() => boardZoom(page)).toBeCloseTo(close / 2, 2);
  // ✕ lets go of it, and the prompt box goes.
  await page.getByRole("button", { name: "Deselect" }).tap();
  await expect(window).not.toHaveClass(/is-selected/);
  await expect(page.getByRole("group", { name: "Prompt Checkout copy" })).toHaveCount(0);
});

test("a flick on the board glides, and stops before its windows leave the view", async ({ page }) => {
  await open(page, "#/overview");
  await expect(page.locator(".canvas__zoom")).toBeVisible();
  await boardSettled(page);
  const viewport = (await page.locator(".canvas__viewport").boundingBox())!;
  const from = { x: Math.round(viewport.x + viewport.width / 2), y: Math.round(viewport.y + viewport.height / 2) };
  // Fast, and let go moving: unbounded, it would carry the board far off.
  await swipe(page, from, 0, -140, 0);
  await boardSettled(page);
  // Some window still shows on the board.
  const shown = await page.locator("[data-window]").evaluateAll((els, v) => els.some((el) => {
    const r = el.getBoundingClientRect();
    return r.bottom > v.y && r.top < v.y + v.height && r.right > v.x && r.left < v.x + v.width;
  }), viewport);
  expect(shown).toBe(true);
});
