import { test, online, showHistory } from "./helpers";
// The web client in a phone's browser, portrait: a fresh Vendetta with nothing in it,
// dialogs as sheets that fit, fields Safari does not zoom into, and no sideways scroll.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 });

/** Opens the app paired, on fixtures (`/reset`) or on a fresh instance of someone who is not the admin (`/empty`). */
async function open(page: Page, world: "reset" | "empty" = "reset", route = "#/") {
  await fetch(`${MOCK}/${world}`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

/** Requests of one type the page sends from now on. */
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

/** The open sheet: on screen whole, the full width, resting on the bottom edge. */
async function expectSheet(page: Page) {
  const sheet = page.locator("dialog[open]").last();
  await expect(sheet).toBeVisible();
  // Its rise has ended.
  await expect.poll(() => sheet.evaluate((d) => d.getAnimations().length)).toBe(0);
  const box = (await sheet.boundingBox())!;
  expect(box.x).toBe(0);
  expect(box.width).toBe(390);
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(Math.round(box.y + box.height)).toBe(844);
  // A tap left the caret out of every field, so no keyboard covers the sheet.
  expect(await page.evaluate(() => document.activeElement?.tagName)).not.toBe("INPUT");
  return sheet;
}

async function noSidewaysScroll(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
}

test("on a fresh Vendetta, New agent starts in Chats", async ({ page }) => {
  const creates = sent(page, "agents");
  await open(page, "empty");
  await expect(page.getByText("No agents yet")).toBeVisible();
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const screen = page.getByRole("dialog", { name: /^New (agent|manager)$/ });
  await expect(screen).toBeVisible();
  // The whole page.
  const box = (await screen.boundingBox())!;
  expect(box).toMatchObject({ x: 0, width: 390 });
  expect(Math.round(box.y + box.height)).toBe(844);
  const project = screen.getByRole("button", { name: /^Project: / });
  await expect(project).toHaveAccessibleName("Project: Chats");
  await project.tap();
  await expect(screen.getByRole("option")).toHaveCount(1);
  await expect(screen.getByRole("option")).toContainText("Chats");
  await screen.getByRole("option").first().tap();
  await noSidewaysScroll(page);
  await screen.getByRole("textbox", { name: "First message" }).fill("Plan the shopping");
  await screen.getByRole("button", { name: "Start the agent in Chats" }).tap();
  await expect.poll(() => creates.find((f) => f.action === "create")?.args).toMatchObject({ prompt: "Plan the shopping" });
});

test("New agent on a phone with projects: the whole page, its project search in a size Safari keeps", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const screen = page.getByRole("dialog", { name: /^New (agent|manager)$/ });
  await screen.getByRole("button", { name: /^Project: / }).tap();
  await expect(screen.getByRole("option", { name: /vendetta/ })).toBeVisible();
  const find = screen.getByRole("textbox", { name: "Find a project" });
  expect(parseFloat(await find.evaluate((e) => getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
  expect(parseFloat(await screen.getByRole("textbox", { name: "First message" }).evaluate((e) => getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
  await noSidewaysScroll(page);
});

/** Stands in for Safari's visual viewport, so a test can raise the keyboard: `keyboard(page, 336)` covers that much, `0` lowers it. */
async function fakeKeyboard(page: Page) {
  await page.addInitScript(() => {
    // As Safari's: always the window's current size, less what the keyboard covers. Read
    // when asked, never kept from the page's start, before its mobile viewport settles.
    let covered = 0;
    let scrolledBy = 0;
    const view = new EventTarget() as EventTarget & { readonly height: number; readonly offsetTop: number; readonly width: number };
    Object.defineProperties(view, {
      height: { get: () => innerHeight - covered },
      offsetTop: { get: () => scrolledBy },
      width: { get: () => innerWidth },
    });
    Object.defineProperty(window, "visualViewport", { value: view });
    (window as unknown as { keyboard: (px: number, scrolled: number) => void }).keyboard = (px, scrolled) => {
      covered = px;
      // Safari scrolls the page under the keyboard to show the field.
      scrolledBy = scrolled;
      view.dispatchEvent(new Event("resize"));
    };
  });
}
const keyboard = (page: Page, px: number, scrolled = 0) => page.evaluate(([px, scrolled]) => (window as unknown as { keyboard: (px: number, s: number) => void }).keyboard(px, scrolled), [px, scrolled]);

test("with the keyboard up, a sheet and a chat's composer stay above it and the chat's header on top", async ({ page }) => {
  await fakeKeyboard(page);
  await open(page);
  await page.getByRole("button", { name: "New agent" }).first().tap();
  await expectSheet(page);
  await keyboard(page, 336);
  const sheet = page.locator("dialog[open]");
  await expect.poll(async () => Math.round(((await sheet.boundingBox())!.y + (await sheet.boundingBox())!.height))).toBe(844 - 336);
  expect((await sheet.boundingBox())!.y).toBeGreaterThanOrEqual(0);
  await keyboard(page, 0);
  await page.keyboard.press("Escape");
  await page.goto("/#/topic/t1");
  const composer = page.getByRole("textbox", { name: /Message/ });
  await expect(composer).toBeVisible();
  await keyboard(page, 336, 120);
  // The app follows the part of the page still seen: its top at the scrolled offset, its bottom at the keys.
  await expect.poll(async () => Math.round((await page.locator(".shell").boundingBox())!.y)).toBe(120);
  const shell = (await page.locator(".shell").boundingBox())!;
  expect(Math.round(shell.height)).toBe(844 - 336);
  const field = (await composer.boundingBox())!;
  expect(field.y + field.height).toBeLessThanOrEqual(120 + 844 - 336);
  expect((await page.locator(".chat__head").boundingBox())!.y).toBeGreaterThanOrEqual(120);
  await expect(page.locator(".tabbar")).toBeHidden();
});

test("home is the iOS app's: a large title, the screens in a tab bar, and pushed screens with a round back button", async ({ page }) => {
  await open(page);
  // The title is large and the tab bar sits at the foot, its buttons the size of a thumb.
  await expect(page.locator(".list-head__menu")).toHaveText("Inbox");
  const dock = page.getByRole("navigation", { name: "Screens" });
  await expect(page.locator(".rail")).toHaveCount(0);
  for (const name of [/^Inbox/, /^Tasks/, /^Voice/, /^More/]) {
    const box = (await dock.getByRole("button", { name }).boundingBox())!;
    expect(box.width).toBeGreaterThanOrEqual(44);
    expect(box.height).toBeGreaterThanOrEqual(44);
  }
  await noSidewaysScroll(page);
  await dock.getByRole("button", { name: /^More/ }).tap();
  await page.getByRole("menuitem", { name: "Settings" }).tap();
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
  const back = page.getByRole("link", { name: "Chats" });
  const box = (await back.boundingBox())!;
  expect(box.width).toBeGreaterThanOrEqual(44);
  expect(box.height).toBeGreaterThanOrEqual(44);
  // Beside the screen's title, never over it.
  expect((await page.getByRole("heading", { name: "Settings" }).boundingBox())!.x).toBeGreaterThan(box.x + box.width);
  await back.tap();
  await expect(dock).toBeVisible();
  // Select agents is in the list's own menu, under its title.
  await page.locator(".list-head__menu").tap();
  await expect(page.getByRole("menuitem", { name: "Select agents" })).toBeVisible();
});

test("in a chat your messages sit on the right, and a long press on a message opens its menu", async ({ page }) => {
  await open(page, "reset", "#/topic/t1");
  const mine = page.locator(".message--owner .bubble--owner").first();
  await expect(mine).toBeVisible();
  const bubble = (await mine.boundingBox())!;
  expect(Math.round(bubble.x + bubble.width)).toBeGreaterThan(390 - 40);
  // The chat's other header buttons are in its menu, as on iOS.
  await expect(page.locator(".chat__head").getByRole("button", { name: "Search in chat" })).toBeHidden();
  await noSidewaysScroll(page);
  const answer = page.locator(".message--agent .bubble").last();
  await answer.scrollIntoViewIfNeeded();
  const at = (await answer.boundingBox())!;
  const point = { x: Math.round(at.x + 20), y: Math.round(at.y + Math.min(at.height / 2, 12)) };
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
  // Held: the menu opens while the finger is still down.
  await expect(page.getByRole("menuitem", { name: "Copy" })).toBeVisible();
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
  await expect(page.getByRole("menuitem", { name: "Copy" })).toBeVisible();
});

test("a phone opens the calendar from the More menu, as on iOS", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "More" }).tap();
  await page.getByRole("menuitem", { name: "Calendar" }).tap();
  await expect(page).toHaveURL(/#\/tasks$/);
  await expect(page.locator(".calendar")).toBeVisible();
});

test("a phone's attach menu offers the camera, as on iOS", async ({ page }) => {
  await open(page, "reset", "#/topic/t4");
  await page.getByRole("button", { name: "Attach" }).tap();
  await expect(page.getByRole("menuitem")).toHaveText(["Photos", "Camera", "File"]);
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("menuitem", { name: "Camera" }).tap();
  const picked = await chooser;
  expect(await picked.element().getAttribute("capture")).toBe("environment");
});

test("each harness draws its declared logo as an image, the dark variant on a dark page; an unknown one its id and the generic icon", async ({ page }) => {
  await open(page);
  await showHistory(page);
  const overview = page.locator(".sidebar");
  const shown = async (name: string) => {
    const mark = overview.getByRole("img", { name, exact: true }).first();
    const img = mark.locator("img:visible");
    await expect(img, name).toHaveCount(1);
    expect(await img.getAttribute("src"), name).toMatch(/^blob:/);
    return (await img.getAttribute("class")) ?? "";
  };
  // A logo with a dark variant shows it on a dark page and the light one on a light page; one without shows its one logo on both.
  expect(await shown("Codex")).toContain("is-dark");
  expect(await shown("Claude")).not.toContain("is-");
  await page.emulateMedia({ colorScheme: "light" });
  expect(await shown("Codex")).toContain("is-light");
  expect(await shown("Claude")).not.toContain("is-");
  // A conversation of a harness the server no longer lists: its id, the generic icon.
  const gone = overview.locator(".row", { hasText: "Old pricing experiment" }).getByRole("img", { name: "pi", exact: true });
  await expect(gone).toBeVisible();
  await expect(gone.locator("img")).toHaveCount(0);
  await expect(gone.locator("svg.provider-icon__generic")).toHaveCount(1);
  await expect(gone).not.toHaveAttribute("data-provider");
});

test("each provider shows as its own small mark, named for assistive technology", async ({ page }) => {
  await open(page);
  await showHistory(page);
  const overview = page.locator(".sidebar");
  for (const [name, key] of [["Claude", "claude"], ["Codex", "codex"], ["OMP", "omp"]]) {
    const mark = overview.getByRole("img", { name, exact: true }).first();
    await expect(mark, name).toBeVisible();
    await expect(mark, name).toHaveAttribute("data-provider", key);
    await expect(mark.locator("img:visible"), name).toBeVisible();
    const size = async (side: "width" | "height") => (await mark.locator("img:visible").boundingBox())?.[side] ?? 99;
    await expect.poll(() => size("width"), { message: name }).toBeLessThanOrEqual(13);
    await expect.poll(() => size("height"), { message: name }).toBeLessThanOrEqual(13);
  }
  await noSidewaysScroll(page);
});
