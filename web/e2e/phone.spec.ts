import { test, online } from "./helpers";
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
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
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

test("on a fresh Vendetta, New agent starts in Chats or offers to make a project, then starts an agent in it", async ({ page }) => {
  const creates = sent(page, "agents");
  await open(page, "empty");
  await expect(page.getByText("No agents yet")).toBeVisible();
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await expect(screen).toBeVisible();
  // The whole page.
  const box = (await screen.boundingBox())!;
  expect(box).toMatchObject({ x: 0, width: 390 });
  expect(Math.round(box.y + box.height)).toBe(844);
  // Chats, the one project there is, and New project in its menu.
  const project = screen.getByRole("button", { name: /^Project: / });
  await expect(project).toHaveAccessibleName("Project: Chats");
  await project.tap();
  await expect(screen.getByRole("option")).toHaveCount(1);
  await expect(screen.getByRole("option")).toContainText("Chats");
  await noSidewaysScroll(page);
  await screen.getByRole("button", { name: "New project…" }).tap();
  const made = await expectSheet(page);
  await expect(made.getByRole("heading", { name: "New project" })).toBeVisible();
  // Safari zooms into a field under 16px when it takes the caret.
  const name = made.getByRole("textbox", { name: "Project name" });
  expect(parseFloat(await name.evaluate((e) => getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
  await name.tap();
  // Typed as a person types it: the sheet says what it becomes, and only nothing usable is an error.
  await name.fill("!!!");
  await expect(made.getByText("Use some letters or digits.")).toBeVisible();
  await expect(made.getByRole("button", { name: "Create" })).toBeDisabled();
  await name.fill("Test626 Groceries");
  await expect(made.getByText("Makes ~/projects/test626-groceries")).toBeVisible();
  await made.getByRole("button", { name: "Create" }).tap();
  await expect(made.getByText("Ready")).toBeVisible();
  await expect(made.getByRole("button", { name: "Done" })).toBeVisible({ timeout: 10_000 });
  await made.getByRole("button", { name: "Done" }).tap();
  // Back on the new chat, the new project is where it starts.
  await expect(project).toHaveAccessibleName("Project: test626-groceries");
  await screen.getByRole("textbox", { name: "First message" }).fill("Plan the shopping");
  await screen.getByRole("button", { name: "Start in test626-groceries" }).tap();
  await expect.poll(() => creates.find((f) => f.action === "create")?.args).toMatchObject({ project: "test626-groceries", cwd: "/home/georgi/projects/test626-groceries" });
});

test("New sandbox project from the menu opens as a sheet a phone can fill in", async ({ page }) => {
  await open(page, "empty");
  await page.getByRole("button", { name: "More" }).tap();
  await page.getByRole("menuitem", { name: "New project" }).tap();
  const sheet = await expectSheet(page);
  await expect(sheet.getByRole("heading", { name: "New project" })).toBeVisible();
  for (const button of await sheet.locator(".dialog__foot .btn, .dialog__head .btn").all()) {
    const box = (await button.boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(44);
  }
  await noSidewaysScroll(page);
  await sheet.getByRole("button", { name: "Cancel" }).tap();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
});

test("New agent on a phone with projects: the whole page, its project search in a size Safari keeps", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const screen = page.getByRole("dialog", { name: "New chat" });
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
  await expect(page.locator(".dock")).toBeHidden();
});

test("home is the iOS app's: the counts where a title would be, the screens in a dock, and pushed screens with a round back button", async ({ page }) => {
  await open(page);
  // The name is for screen readers; the header shows the counts, level with its buttons.
  const name = page.getByRole("heading", { name: "Vendetta", level: 1 });
  await expect(name).toBeAttached();
  expect((await name.boundingBox())!.width).toBeLessThanOrEqual(1);
  const head = (await page.locator(".sidebar__head").boundingBox())!;
  const counts = (await page.locator(".sidebar__summary").boundingBox())!;
  const more = (await page.getByRole("button", { name: "More" }).boundingBox())!;
  expect(head.height).toBeLessThanOrEqual(46);
  expect(Math.abs(counts.y + counts.height / 2 - (more.y + more.height / 2))).toBeLessThanOrEqual(2);
  // The desktop's list of screens gives its room to the chats.
  await expect(page.locator(".sidebar__nav")).toBeHidden();
  const dock = page.getByRole("navigation", { name: "Screens" });
  for (const name of ["Chats", "Overview", "Tasks", "Schedules", "Settings"]) {
    const box = (await dock.getByRole("button", { name }).boundingBox())!;
    expect(box.width).toBeGreaterThanOrEqual(44);
    expect(box.height).toBeGreaterThanOrEqual(44);
  }
  await noSidewaysScroll(page);
  await dock.getByRole("button", { name: "Settings" }).tap();
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
  const back = page.getByRole("link", { name: "Chats" });
  const box = (await back.boundingBox())!;
  expect(box.width).toBeGreaterThanOrEqual(44);
  expect(box.height).toBeGreaterThanOrEqual(44);
  // Beside the screen's title, never over it.
  expect((await page.getByRole("heading", { name: "Settings" }).boundingBox())!.x).toBeGreaterThan(box.x + box.width);
  await back.tap();
  await expect(dock).toBeVisible();
  // Select agents moved into the menu; the dock's circle starts one.
  await page.getByRole("button", { name: "More" }).tap();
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
  await page.getByRole("radio", { name: "History" }).tap();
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
  await page.getByRole("radio", { name: "History" }).tap();
  const overview = page.locator(".sidebar");
  for (const [name, key] of [["Claude", "claude"], ["Codex", "codex"], ["OMP", "omp"]]) {
    const mark = overview.getByRole("img", { name, exact: true }).first();
    await expect(mark, name).toBeVisible();
    await expect(mark, name).toHaveAttribute("data-provider", key);
    const box = (await mark.locator("img:visible").boundingBox())!;
    expect(box.width, name).toBeLessThanOrEqual(12);
    expect(box.height, name).toBeLessThanOrEqual(12);
  }
  await noSidewaysScroll(page);
});
