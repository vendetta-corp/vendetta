// The keyboard: a chat's message box takes the caret when it opens, the chat switcher, rebinding
// a shortcut in Settings and using it, and the cheat sheet.
import { type Page, expect, test } from "@playwright/test";
import { open, row } from "./helpers";

const field = (page: Page) => page.locator(".chat .composer__field");

test.describe("on a computer", () => {
  test("opening a chat, and switching to another, puts the caret in its message box", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(field(page)).toBeFocused();
    await row(page, "Product photos").click();
    await expect(page).toHaveURL(/#\/topic\/t5$/);
    await expect(field(page)).toBeFocused();
    // The chat list's keys move on, and the caret with them.
    await page.keyboard.press("Alt+ArrowUp");
    await expect(page).toHaveURL(/#\/topic\/t4$/);
    await expect(field(page)).toBeFocused();
    // Escape leaves the box, and a second leaves the chat.
    await page.keyboard.press("Escape");
    await expect(field(page)).not.toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page).toHaveURL(/#\/$/);
  });

  test("a chat that opens while the owner types in a dialog leaves the caret there", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(field(page)).toBeFocused();
    await page.keyboard.press("Alt+n");
    const dialog = page.getByRole("dialog", { name: "New chat" });
    await expect(dialog).toBeVisible();
    await page.keyboard.type("half a na");
    const typing = await page.evaluateHandle(() => document.activeElement!);
    expect(await dialog.evaluate((d, el) => d.contains(el), typing)).toBe(true);
    // A link, or a notification, opens another chat behind the dialog.
    await page.evaluate(() => (location.hash = "#/topic/t5"));
    await expect(page.getByRole("main", { name: "Product photos" })).toBeAttached();
    await page.waitForTimeout(300);
    expect(await page.evaluate((el) => document.activeElement === el, typing)).toBe(true);
  });

  test("the switcher finds a chat by a few of its letters and opens it from the keyboard", async ({ page }) => {
    await open(page, "#/topic/t5");
    await page.keyboard.press("Control+k");
    const switcher = page.getByRole("dialog", { name: "Jump to a chat" });
    await expect(switcher).toBeVisible();
    const input = switcher.getByRole("combobox", { name: "Chat or project" });
    await expect(input).toBeFocused();
    // Every chat is listed, as the sidebar orders them, with its project, provider, and state.
    await expect(switcher.getByRole("option").first()).toContainText("Master");
    await input.fill("chk cpy");
    const first = switcher.getByRole("option").first();
    await expect(first).toContainText("Checkout copy");
    await expect(first).toContainText("acme-art.shop");
    await expect(first).toContainText("Claude");
    await expect(first).toContainText("Ready");
    await expect(first).toHaveAttribute("aria-selected", "true");
    // A project's name finds its chats too; the arrows choose and Enter opens.
    await input.fill("acme");
    await expect(switcher.getByRole("option")).not.toHaveCount(0);
    await input.press("ArrowDown");
    await expect(switcher.getByRole("option").nth(1)).toHaveAttribute("aria-selected", "true");
    const second = (await switcher.getByRole("option").nth(1).locator(".switcher__title").textContent())!;
    await input.press("Enter");
    await expect(switcher).toHaveCount(0);
    await expect(page.getByRole("main", { name: second })).toBeVisible();
    await expect(field(page)).toBeFocused();
    // Escape closes it, and nothing opens.
    await page.keyboard.press("Control+k");
    await page.keyboard.type("zzzz");
    await expect(page.getByRole("dialog", { name: "Jump to a chat" })).toContainText("No chat matches.");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog", { name: "Jump to a chat" })).toHaveCount(0);
  });

  test("Alt+Shift and a digit opens that chat of the list", async ({ page }) => {
    await open(page, "#/topic/t5");
    await page.keyboard.press("Alt+Shift+1");
    await expect(page).toHaveURL(/#\/topic\/master$/);
  });

  test("a shortcut rebound in Settings works at once, keeps after a reload, and warns of clashes", async ({ page }) => {
    await open(page, "#/settings");
    const panel = page.getByRole("region", { name: "Shortcuts" });
    const switcherRow = panel.locator('[data-action="switcher"]');
    await expect(switcherRow).toContainText("Ctrl K");
    await switcherRow.getByRole("button", { name: "Change Jump to a chat" }).click();
    await expect(switcherRow).toContainText("Press the keys");
    await page.keyboard.press("Alt+p");
    await expect(switcherRow).toContainText("Alt P");
    await expect(switcherRow.getByRole("button", { name: "Reset Jump to a chat" })).toBeVisible();
    // A key another action has, or the browser's own, is said so.
    const overview = panel.locator('[data-action="overview"]');
    await overview.getByRole("button", { name: "Change Overview" }).click();
    await page.keyboard.press("Alt+n");
    await expect(overview.getByRole("alert")).toHaveText("Alt N is also New agent: only the one listed first runs.");
    await overview.getByRole("button", { name: "Change Overview" }).click();
    await page.keyboard.press("Control+l");
    await expect(overview).toContainText("It replaces the browser’s own: it goes to the address bar.");
    await overview.getByRole("button", { name: "Reset Overview" }).click();
    await expect(overview).toContainText("Alt O");
    await expect(overview.locator(".shortcut__note")).toHaveCount(0);

    await page.reload();
    await expect(page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="switcher"]')).toContainText("Alt P");
    await page.goto("/#/topic/t4");
    await expect(field(page)).toBeFocused();
    await page.keyboard.press("Control+k");
    await page.waitForTimeout(200);
    await expect(page.getByRole("dialog", { name: "Jump to a chat" })).toHaveCount(0);
    // From the message box too: the key has a modifier.
    await page.keyboard.press("Alt+p");
    await expect(page.getByRole("dialog", { name: "Jump to a chat" })).toBeVisible();
    await page.keyboard.press("Escape");

    // Cleared, it does nothing; Reset all brings back every default.
    await page.goto("/#/settings");
    const row2 = page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="switcher"]');
    await row2.getByRole("button", { name: "Clear Jump to a chat" }).click();
    await expect(row2).toContainText("None");
    await page.getByRole("region", { name: "Shortcuts" }).getByRole("button", { name: "Reset all" }).click();
    await expect(row2).toContainText("Ctrl K");
  });

  test("? shows the cheat sheet of the keys as bound, but types into a text box", async ({ page }) => {
    await open(page, "#/topic/t4", { shortcuts: JSON.stringify({ markRead: ["Alt+Shift+R"] }) });
    await expect(field(page)).toBeFocused();
    await page.keyboard.type("?");
    await expect(field(page)).toHaveText("?");
    await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toHaveCount(0);
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Escape");
    await page.keyboard.press("?");
    const sheet = page.getByRole("dialog", { name: "Keyboard shortcuts" });
    await expect(sheet).toBeVisible();
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Jump to a chat" })).toContainText("Ctrl K");
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Mark as read" })).toContainText("Alt Shift R");
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Chat 1 to 9 in the list" })).toContainText("Alt Shift 1…9");
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Send" })).toContainText("Enter");
    await sheet.getByRole("button", { name: "Change shortcuts" }).click();
    await expect(page).toHaveURL(/#\/shortcuts$/);
    await expect(page.getByRole("region", { name: "Shortcuts" })).toBeInViewport();
  });

  test("buttons and menus show their keys", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(page.getByRole("button", { name: "New agent" })).toHaveAttribute("title", "New agent (Alt N)");
    await expect(page.getByRole("main").getByRole("button", { name: "Search in chat" })).toHaveAttribute("title", "Search in chat (/)");
    await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menuitem", { name: "Search in chat" })).toContainText("/");
  });
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("opening a chat leaves the keyboard down", async ({ page }) => {
    await open(page);
    await row(page, "Checkout copy").click();
    await expect(field(page)).toBeVisible();
    await page.waitForTimeout(300);
    await expect(field(page)).not.toBeFocused();
  });
});
