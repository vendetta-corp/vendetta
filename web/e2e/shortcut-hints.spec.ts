// Shortcut hints: each control with keys shows them beside it, as bound now; Settings turns them
// off, and a touch screen never shows them.
import { type Page, expect, test } from "@playwright/test";
import { open, row } from "./helpers";

const hint = (scope: ReturnType<Page["locator"]>) => scope.locator(".key-hint");

test.describe("on a computer", () => {
  // Wide enough for the sidebar to keep its long hints, Alt+Shift+1 and the like.
  test.use({ viewport: { width: 1920, height: 1000 } });

  test("controls show their keys where they act", async ({ page }) => {
    await open(page, "#/topic/t4");
    const sidebar = page.locator(".sidebar");
    await expect(hint(sidebar.locator(".nav-item", { hasText: "Overview" }))).toHaveText("Alt+O");
    await expect(hint(sidebar.locator(".sidebar__search"))).toHaveText("Ctrl+Shift+K");
    await expect(sidebar.locator(".sidebar__head .key-hint", { hasText: "Alt+N" })).toBeVisible();
    // The Master its own keys, then the list's first chats by their place.
    await expect(hint(row(page, "Master").first())).toHaveText("Alt+Shift+M");
    await expect(hint(row(page, "Release notes").first())).toHaveText("Alt+Shift+2");
    // The chat's bar: search and the inspector.
    const bar = page.getByRole("main").locator(".chat__actions");
    await expect(bar.locator(".key-hint", { hasText: "/" })).toBeVisible();
    await expect(bar.locator(".key-hint", { hasText: "Alt+\\" })).toBeVisible();
    // The message box: Esc while in it, its own keys once away.
    const composer = page.locator(".chat .composer__row");
    await expect(composer.locator(".key-hint:visible")).toHaveText("Esc");
    await page.keyboard.press("Escape");
    await expect(composer.locator(".key-hint:visible")).toHaveText("Alt+I");
    // Menus too, and Mark all as read has none until it is bound.
    await expect(sidebar.getByRole("button", { name: "Mark all as read" })).toBeVisible();
    await expect(sidebar.locator(".sidebar__head .key-hint", { hasText: /Mark/ })).toHaveCount(0);
    await row(page, "Release notes").first().click({ button: "right" });
    await expect(page.getByRole("menuitem", { name: "Mark as read" })).toBeVisible();
  });

  test("hints follow a rebinding at once, and an unbound action shows none", async ({ page }) => {
    await open(page, "#/settings");
    const overview = page.locator('.sidebar .nav-item[aria-label="Overview"] .key-hint');
    await expect(overview).toHaveText("Alt+O");
    const panel = page.getByRole("region", { name: "Shortcuts" });
    await panel.locator('[data-action="overview"]').getByRole("button", { name: "Change Overview" }).click();
    await page.keyboard.press("Alt+Shift+O");
    await expect(overview).toHaveText("Alt+Shift+O");
    await panel.locator('[data-action="overview"]').getByRole("button", { name: "Clear Overview" }).click();
    await expect(overview).toHaveCount(0);
    // Bound, Mark all as read shows its keys, and they ask before they mark.
    await panel.locator('[data-action="markAllRead"]').getByRole("button", { name: "Change Mark all as read" }).click();
    await page.keyboard.press("Alt+Shift+A");
    const head = page.locator(".sidebar__head");
    await expect(head.locator(".key-hint", { hasText: "Alt+Shift+A" })).toBeVisible();
    await page.keyboard.press("Alt+Shift+A");
    await expect(head.getByRole("button", { name: /^Mark \d+ chats as read$/ })).toBeVisible();
    await page.keyboard.press("Alt+Shift+A");
    await expect(page.locator(".toast")).toHaveText(/^Marked \d+ chats as read$/);
  });

  test("Settings turns the hints off, and back on", async ({ page }) => {
    await open(page, "#/settings");
    await expect(page.locator(".sidebar .key-hint:visible").first()).toBeVisible();
    const toggle = page.getByRole("region", { name: "Shortcuts" }).getByRole("switch", { name: "Show shortcut hints" });
    await expect(toggle).toBeChecked();
    await toggle.click();
    await expect(page.locator(".key-hint")).toHaveCount(0);
    // Tooltips keep the keys.
    await expect(page.locator(".sidebar__head").getByRole("button", { name: "New agent" })).toHaveAttribute("title", "New agent (Alt N)");
    await page.reload();
    await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(".key-hint")).toHaveCount(0);
    await page.getByRole("region", { name: "Shortcuts" }).getByRole("switch", { name: "Show shortcut hints" }).click();
    await expect(page.locator(".sidebar .key-hint:visible").first()).toBeVisible();
  });

  test("on a Mac they read in symbols", async ({ page }) => {
    await page.addInitScript(() => Object.defineProperty(navigator, "platform", { get: () => "MacIntel" }));
    await open(page, "#/topic/t4");
    await expect(page.locator('.sidebar .nav-item[aria-label="Overview"] .key-hint')).toHaveText("⌥O");
    await expect(page.locator(".sidebar__search .key-hint")).toHaveText("⌘⇧K");
    await expect(hint(row(page, "Release notes").first())).toHaveText("⌥⇧2");
  });
});

test.describe("on a narrow window", () => {
  test.use({ viewport: { width: 1280, height: 900 } });

  test("the sidebar keeps its room: long hints go from the rows and the header", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(page.locator('.sidebar .nav-item[aria-label="Overview"] .key-hint')).toBeVisible();
    await expect(page.locator(".sidebar .row .key-hint:visible")).toHaveCount(0);
    await expect(page.locator(".sidebar__head .key-hint:visible")).toHaveCount(0);
  });
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("no hints show", async ({ page }) => {
    await open(page);
    await expect(row(page, "Release notes").first()).toBeVisible();
    await expect(page.locator(".key-hint")).toHaveCount(0);
    await row(page, "Checkout copy").click();
    await expect(page.locator(".chat .composer__field")).toBeVisible();
    await expect(page.locator(".key-hint")).toHaveCount(0);
  });
});
