// Mark as Read reaches everything beneath what it is chosen on: a chat, a manager's team wherever it runs,
// a project as it shows, and a selection; one toast says how many chats it marked.
import { type Page, expect } from "@playwright/test";
import { open, row, selectionBar, test } from "./helpers";

// docs-site: Docs lead has one unread reply; its member Changelog sweep, running in acme-art.shop, has three,
// and API reference lead's own team two more, one each.
const team = ["Docs lead", "Changelog sweep", "API reference lead", "Endpoint examples", "Error codes table"];

/** The first chat-list row titled exactly `title`: a row's other words may name another chat. */
const titledRow = (page: Page, title: string) => page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) }).first();

async function unreadIn(page: Page, titles: string[]) {
  const counts: string[] = [];
  for (const title of titles) counts.push((await titledRow(page, title).locator(".badge").allTextContents()).join(""));
  return counts;
}

test("a project's Mark as read marks every chat it shows, its manager's team elsewhere and muted chats included", async ({ page }) => {
  await open(page);
  await expect.poll(() => unreadIn(page, ["Docs lead", "Changelog sweep"])).toEqual(["1", "3"]);
  const project = page.locator(".project", { hasText: "docs-site" });
  await project.hover();
  await project.getByRole("button", { name: "Actions for docs-site" }).click();
  await page.getByRole("menuitem", { name: "Mark as read" }).click();
  await expect(page.locator(".toast")).toHaveText("Marked 5 chats as read");
  await expect.poll(() => unreadIn(page, team)).toEqual(["", "", "", "", ""]);
  // Nothing left to mark: the menu no longer offers it.
  await project.getByRole("button", { name: "Actions for docs-site" }).click();
  await expect(page.getByRole("menuitem", { name: "Open project" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Mark as read" })).toHaveCount(0);
});

test("a manager's Mark as read marks its team at any depth, each chat once", async ({ page }) => {
  await open(page);
  await titledRow(page, "Docs lead").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Mark as read" }).click();
  await expect(page.locator(".toast")).toHaveText("Marked 5 chats as read");
  await expect.poll(() => unreadIn(page, team)).toEqual(["", "", "", "", ""]);
});

test("a selection's Mark as Read marks each chosen chat and a chosen manager's team", async ({ page }) => {
  await open(page);
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Checkout copy" }).click();
  await page.getByRole("checkbox", { name: "Select API reference lead" }).first().click();
  await selectionBar(page).getByRole("button", { name: "Mark as Read" }).click();
  await expect(page.locator(".toast")).toHaveText("Marked 4 chats as read");
  await expect(selectionBar(page)).toHaveCount(0);
  await expect.poll(() => unreadIn(page, ["Checkout copy", "API reference lead", "Endpoint examples", "Error codes table", "Docs lead"])).toEqual(["", "", "", "", "1"]);
});

test("the project screen's Mark as read marks what it lists, then goes", async ({ page }) => {
  await open(page, "#/project/docs-site");
  const screen = page.getByRole("main", { name: "docs-site" });
  await screen.getByRole("button", { name: "Mark as read" }).click();
  await expect(page.locator(".toast")).toHaveText("Marked 5 chats as read");
  await expect(screen.getByRole("button", { name: "Mark as read" })).toHaveCount(0);
});

test.describe("on a phone", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, deviceScaleFactor: 3 });

  test("a project's Mark as read from its header", async ({ page }) => {
    await open(page);
    const project = page.locator(".project", { hasText: "docs-site" });
    await project.getByRole("button", { name: "Actions for docs-site" }).tap();
    await page.getByRole("menuitem", { name: "Mark as read" }).tap();
    await expect(page.locator(".toast")).toHaveText("Marked 5 chats as read");
    await expect.poll(() => unreadIn(page, team)).toEqual(["", "", "", "", ""]);
  });
});

/** The `read` frames the page sends. */
function readFrames(page: Page) {
  const frames: { reads?: { topic: string }[] }[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      if (typeof payload !== "string" || !payload.includes('"read"')) return;
      const frame = JSON.parse(payload);
      if (frame.type === "read") frames.push(frame);
    }),
  );
  return frames;
}

async function markAll(page: Page, press: (button: ReturnType<Page["getByRole"]>) => Promise<void>) {
  const frames = readFrames(page);
  await open(page);
  await expect.poll(() => unreadIn(page, ["Docs lead", "Checkout copy"])).toEqual(["1", "2"]);
  const head = page.locator(".sidebar__head");
  await press(head.getByRole("button", { name: "Mark all as read" }));
  // Asked in place: nothing is marked yet.
  const confirm = head.getByRole("button", { name: /^Mark \d+ chats as read$/ });
  await expect(confirm).toBeVisible();
  const count = Number((await confirm.textContent())!.match(/\d+/)![0]);
  expect(count).toBeGreaterThan(5);
  expect(await unreadIn(page, ["Docs lead", "Checkout copy"])).toEqual(["1", "2"]);
  await press(confirm);
  await expect(page.locator(".toast")).toHaveText(`Marked ${count} chats as read`);
  await expect(page.locator(".sidebar .badge")).toHaveCount(0);
  await expect(head.getByRole("button", { name: /Mark all as read|chats as read/ })).toHaveCount(0);
  await expect.poll(() => frames.length).toBe(1);
  expect(frames[0].reads).toHaveLength(count);
}

test("Mark all as read asks in place, then marks every unread chat in one request", async ({ page }) => {
  await markAll(page, (button) => button.click());
});

test("Mark all as read stops asking after a while, marking nothing", async ({ page }) => {
  await open(page);
  const head = page.locator(".sidebar__head");
  await head.getByRole("button", { name: "Mark all as read" }).click();
  await expect(head.getByRole("button", { name: /^Mark \d+ chats as read$/ })).toBeVisible();
  await expect(head.getByRole("button", { name: "Mark all as read" })).toBeVisible({ timeout: 6_000 });
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
});

test.describe("Mark all as read on a phone", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, deviceScaleFactor: 3 });

  test("two taps mark every unread chat", async ({ page }) => {
    await markAll(page, (button) => button.tap());
  });
});
