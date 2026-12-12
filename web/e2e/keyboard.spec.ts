// The keyboard without a leader: single keys act whenever no text box has the caret, Enter puts it
// in the message box, Backspace and Alt+← go back, and every list numbers its rows 1–9, then A1–A9,
// B1–B9, … Their badges share one right-aligned column. Settings rebinds them, refusing a key
// another action has. KEYS_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";
import { open, row, settled, test, online } from "./helpers";

const SHOTS = process.env.KEYS_SHOTS;
const field = (page: Page) => page.locator(".chat .composer__field");
const badges = (page: Page) => page.locator(".sidebar__list [data-key-badge]");
const tab = (page: Page, name: string) => page.locator(".sidebar__views").getByRole("radio", { name });

/** Leaves the message box, as the owner does before moving on. */
async function leaveBox(page: Page) {
  await page.keyboard.press("Escape");
  await expect(field(page)).not.toBeFocused();
}

test.describe("on a computer", () => {
  test("a screen's letter acts alone, with no leader, but types while a text box has the caret", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(field(page)).toBeFocused();
    // In the message box the letter is text.
    await page.keyboard.press("h");
    await expect(field(page)).toHaveText("h");
    await expect(tab(page, "History")).not.toBeChecked();
    await page.keyboard.press("Backspace");
    await expect(field(page)).toHaveText("");
    // Backspace there deleted a letter: the chat is still open.
    await expect(page).toHaveURL(/#\/topic\/t4$/);
    await leaveBox(page);
    await page.keyboard.press("h");
    await expect(tab(page, "History")).toBeChecked();
    await page.keyboard.press("l");
    await expect(tab(page, "Chats")).toBeChecked();
    await page.keyboard.press("c");
    await expect(page).toHaveURL(/#\/tasks$/);
    await expect(page.getByRole("radio", { name: "Calendar" })).toHaveAttribute("aria-checked", "true");
    await page.keyboard.press("r");
    await expect(page).toHaveURL(/#\/schedules$/);
    await page.keyboard.press("s");
    await expect(page).toHaveURL(/#\/settings$/);
    // The search: "/" opens it, and there a letter types.
    await page.keyboard.press("/");
    const search = page.getByRole("dialog", { name: "Search" }).getByRole("combobox");
    await expect(search).toBeFocused();
    await page.keyboard.type("so");
    await expect(search).toHaveValue("so");
    await expect(page).toHaveURL(/#\/settings$/);
    await page.keyboard.press("Escape");
    await expect(search).toHaveCount(0);
    await expect(page.locator(".sidebar__search input")).not.toBeFocused();
    // A plugin's screen takes the letter its badge shows.
    const changes = page.locator(".sidebar .nav-item", { hasText: "Changes" });
    const letter = (await changes.getAttribute("data-key-badge"))!;
    expect(letter).toMatch(/^[A-Z]$/);
    await page.keyboard.press(letter.toLowerCase());
    await expect(changes).toHaveAttribute("aria-current", "page");
  });

  test("Enter puts the caret in the message box; a chat opened from the keyboard leaves it out", async ({ page }) => {
    await open(page, "#/topic/t4");
    await leaveBox(page);
    await page.keyboard.press("Alt+ArrowUp");
    await expect(page).not.toHaveURL(/#\/topic\/t4$/);
    // Opened from the keyboard: the next key goes on from here.
    await expect(field(page)).toBeVisible();
    await settled(page);
    await expect(field(page)).not.toBeFocused();
    await page.keyboard.press("Enter");
    await expect(field(page)).toBeFocused();
    await page.keyboard.type("hello");
    await expect(field(page)).toHaveText("hello");
    // From the box, the chat keys still move, and the caret with them.
    await page.keyboard.press("Alt+ArrowDown");
    await expect(page).toHaveURL(/#\/topic\/t4$/);
    await expect(field(page)).toBeFocused();
    // A mouse click on a chat still puts the caret in its box.
    await leaveBox(page);
    await row(page, "Product photos").click();
    await expect(page).toHaveURL(/#\/topic\/t5$/);
    await expect(field(page)).toBeFocused();
  });

  test("Alt+. opens the chat's actions from the message box; arrows move, Escape closes", async ({ page }) => {
    await open(page, "#/topic/t4");
    await page.keyboard.press("Enter");
    await expect(field(page)).toBeFocused();
    await page.keyboard.press("Alt+Period");
    const menu = page.locator(".menu-layer [role=menu]");
    await expect(menu.getByRole("menuitem", { name: /Mute/ })).toBeVisible();
    const first = menu.locator("[role=menuitem]:not(:disabled)").first();
    await expect(first).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(first).not.toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator(".menu-layer")).toHaveCount(0);
    await expect(page).toHaveURL(/#\/topic\/t4$/);
  });

  test("Backspace and Alt+← go back: out of a project in the list first, then off the screen", async ({ page }) => {
    await open(page, "#/settings");
    await page.keyboard.press("Backspace");
    await expect(page).toHaveURL(/#\/$/);
    await page.keyboard.press("t");
    await expect(page).toHaveURL(/#\/tasks$/);
    await page.keyboard.press("Alt+ArrowLeft");
    await expect(page).toHaveURL(/#\/$/);
    // The projects layout: a project's key enters it, Backspace leaves it.
    await page.keyboard.press("p");
    await expect(page.locator(".sidebar .hinted--layout").getByRole("radio", { name: "Projects" })).toBeChecked();
    await expect(badges(page).first()).toHaveAttribute("data-key-badge", "1");
    // vendetta's key, wherever the list puts it.
    const project = page.locator('.sidebar__list button.row__link[aria-label^="vendetta:"]');
    for (const k of (await project.getAttribute("data-key-badge"))!) await page.keyboard.press(k.toLowerCase());
    const back = page.getByRole("button", { name: "Back to projects" });
    await expect(back).toBeVisible();
    // Inside, the project's agents are numbered from 1 again.
    await expect(badges(page).first()).toHaveAttribute("data-key-badge", "1");
    if (SHOTS) await page.locator(".sidebar").screenshot({ path: `${SHOTS}/project.png` });
    await page.keyboard.press("Backspace");
    await expect(back).toHaveCount(0);
    await page.keyboard.press("u");
    await expect(page.locator(".sidebar .hinted--layout").getByRole("radio", { name: "Tree" })).toBeChecked();
  });

  test("every list numbers its rows 1–9, then A1–A9: a digit opens a row, a page's letter waits for one", async ({ page }) => {
    await open(page, "#/");
    const keys = await badges(page).evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset.keyBadge));
    expect(keys.length).toBeGreaterThan(10);
    expect(keys.slice(0, 11)).toEqual(["1", "2", "3", "4", "5", "6", "7", "8", "9", "A1", "A2"]);
    const linkOf = async (key: string) => (await badges(page).nth(keys.indexOf(key)).getAttribute("href"))!;
    await page.keyboard.press("2");
    await expect(page).toHaveURL(new RegExp(`${(await linkOf("2")).replace(/[/#]/g, "\\$&")}$`));
    await expect(field(page)).not.toBeFocused();
    // A, then a digit: the tenth row on.
    await page.keyboard.press("a");
    await expect(page.locator("html")).toHaveAttribute("data-list-page", "A");
    await expect(badges(page).nth(9)).toHaveClass(/is-paged/);
    await expect(badges(page).nth(0)).not.toHaveClass(/is-paged/);
    if (SHOTS) await page.locator(".sidebar").screenshot({ path: `${SHOTS}/page-a.png` });
    await page.keyboard.press("2");
    await expect(page).toHaveURL(new RegExp(`${(await linkOf("A2")).replace(/[/#]/g, "\\$&")}$`));
    await expect(page.locator("html")).not.toHaveAttribute("data-list-page", /./);
    // A page waits only so long: its digit after that is a row of the first nine.
    await page.keyboard.press("a");
    await expect(page.locator("html")).toHaveAttribute("data-list-page", "A");
    await expect(page.locator("html")).not.toHaveAttribute("data-list-page", /./);
    await page.keyboard.press("3");
    await expect(page).toHaveURL(new RegExp(`${(await linkOf("3")).replace(/[/#]/g, "\\$&")}$`));
    // Escape drops a page and nothing else: the chat stays open.
    await page.keyboard.press("a");
    await page.keyboard.press("Escape");
    await expect(page.locator("html")).not.toHaveAttribute("data-list-page", /./);
    await expect(page).toHaveURL(new RegExp(`${(await linkOf("3")).replace(/[/#]/g, "\\$&")}$`));
    // History numbers its rows the same way.
    await page.keyboard.press("h");
    await expect(tab(page, "History")).toBeChecked();
    await expect(badges(page).first()).toHaveAttribute("data-key-badge", "1");
    await expect(badges(page).nth(9)).toHaveAttribute("data-key-badge", "A1");
  });

  test("the badges stand in one right-aligned column, counts to their left", async ({ page }) => {
    await open(page, "#/");
    await expect(badges(page).first()).toBeVisible();
    const columns = await page.locator(".sidebar .nav-item, .sidebar__list [data-key-line]").evaluateAll((els) =>
      els.map((el) => {
        const after = getComputedStyle(el, "::after");
        const right = el.getBoundingClientRect().right - parseFloat(getComputedStyle(el).paddingRight) - parseFloat(after.marginRight);
        const count = el.querySelector(".nav-item__count, .row__time");
        return { right, width: parseFloat(after.width), content: after.content, countRight: count?.getBoundingClientRect().right };
      }),
    );
    expect(columns.length).toBeGreaterThan(10);
    const right = columns[0].right;
    for (const c of columns) {
      expect(c.content).not.toBe("none");
      expect(Math.abs(c.right - right)).toBeLessThanOrEqual(0.5);
      // "1" and "A1" are as wide.
      expect(c.width).toBe(columns[0].width);
      if (c.countRight !== undefined) expect(c.countRight).toBeLessThanOrEqual(c.right - c.width);
    }
    if (SHOTS) {
      await page.locator(".sidebar").screenshot({ path: `${SHOTS}/sidebar-dark.png` });
      await page.emulateMedia({ colorScheme: "light" });
      await settled(page);
      await page.locator(".sidebar").screenshot({ path: `${SHOTS}/sidebar-light.png` });
    }
    // Hints off: no badges, and the keys still work.
    await page.keyboard.press("s");
    await page.getByRole("region", { name: "Shortcuts" }).getByRole("switch", { name: "Show shortcut hints" }).click();
    await expect(page.locator(".shows-keys")).toHaveCount(0);
    await page.keyboard.press("2");
    await expect(page).toHaveURL(/#\/topic\//);
  });

  test("Settings rebinds a key, refuses one another action has, edits the list pages, and resets", async ({ page }) => {
    await open(page, "#/settings");
    const panel = page.getByRole("region", { name: "Shortcuts" });
    const overview = panel.locator('.shortcut[data-action="overview"]');
    await overview.getByRole("button", { name: "Change Overview" }).click();
    // History has H: refused, and nothing changes.
    await page.keyboard.press("h");
    await expect(overview.getByRole("alert")).toHaveText("H is already History.");
    await page.keyboard.press("3");
    await expect(overview.getByRole("alert")).toHaveText("3 opens a row of the list.");
    await page.keyboard.press("a");
    await expect(overview.getByRole("alert")).toContainText("A is already Rows past the ninth");
    // Apps has J, a plugin's screen: refused too.
    await page.keyboard.press("j");
    await expect(overview.getByRole("alert")).toHaveText("J is already Apps.");
    await page.keyboard.press("d");
    await expect(overview.locator(".shortcut__keys")).toHaveText("D");
    await expect(page.locator(".sidebar .nav-item", { hasText: "Overview" })).toHaveAttribute("data-key-badge", "D");
    // It works at once.
    await page.keyboard.press("d");
    await expect(page).not.toHaveURL(/#\/settings$/);
    await page.goto("/#/settings");
    await page.reload();
    await online(page);
    await expect(overview.locator(".shortcut__keys")).toHaveText("D");
    // The list pages: typed in order, Enter saves; a bound letter is refused.
    const pages = panel.locator('.shortcut[data-action="listPages"]');
    await pages.getByRole("button", { name: /^Change Rows past the ninth/ }).click();
    await page.keyboard.press("h");
    await expect(pages.getByRole("alert")).toHaveText("H is already History.");
    await page.keyboard.press("d");
    await expect(pages.getByRole("alert")).toHaveText("D is already Overview.");
    await page.keyboard.press("f");
    await page.keyboard.press("Enter");
    await expect(pages.locator(".shortcut__keys")).toHaveText("F");
    await expect(page.locator(".sidebar__list [data-key-badge]").nth(9)).toHaveAttribute("data-key-badge", "F1");
    if (SHOTS) await panel.screenshot({ path: `${SHOTS}/settings.png` });
    await panel.getByRole("button", { name: "Reset all" }).click();
    await expect(overview.locator(".shortcut__keys")).toHaveText("O");
    await expect(page.locator(".sidebar__list [data-key-badge]").nth(9)).toHaveAttribute("data-key-badge", "A1");
  });

  test("? lists the keys as bound, and types into a text box", async ({ page }) => {
    await open(page, "#/topic/t4");
    await page.keyboard.type("?");
    await expect(field(page)).toHaveText("?");
    await page.keyboard.press("Backspace");
    await leaveBox(page);
    await page.keyboard.press("?");
    const sheet = page.getByRole("dialog", { name: "Keyboard shortcuts" });
    await expect(sheet).toBeVisible();
    await expect(sheet.getByRole("region", { name: "Go to" })).toContainText("History");
    await expect(sheet.getByRole("region", { name: "Go to" })).toContainText("Changes");
    await expect(sheet.getByRole("region", { name: "Lists" })).toContainText("The first nine rows");
    await expect(sheet).toContainText("A1–A9");
    if (SHOTS) await sheet.screenshot({ path: `${SHOTS}/cheat-sheet.png` });
    // A dialog has the keyboard: H does nothing behind it.
    await page.keyboard.press("h");
    await expect(tab(page, "History")).not.toBeChecked();
    await page.keyboard.press("Escape");
    await expect(sheet).toHaveCount(0);
  });

  test("the sidebar nav collapses to one icon row, remembers the choice, and keeps shortcuts working", async ({ page }) => {
    await open(page, "#/");
    const nav = page.locator(".sidebar__nav");
    await expect(nav).toBeVisible();
    const expandedHeight = (await nav.boundingBox())!.height;
    expect(expandedHeight).toBeGreaterThan(180);

    await nav.getByRole("button", { name: "Collapse navigation" }).click();
    await expect(nav).toHaveClass(/is-collapsed/);
    const collapsedHeight = (await nav.boundingBox())!.height;
    expect(collapsedHeight).toBeLessThan(50);

    // Every collapsed nav icon sits on the same horizontal row, with no ::after key badge.
    const items = await nav.locator(".nav-item").evaluateAll((els) =>
      els.map((el) => ({
        top: el.getBoundingClientRect().top,
        after: getComputedStyle(el, "::after").content,
      })),
    );
    expect(items.length).toBeGreaterThanOrEqual(7);
    for (const item of items) {
      expect(Math.abs(item.top - items[0].top)).toBeLessThanOrEqual(2);
      expect(item.after).toBe("none");
    }

    if (SHOTS) {
      await page.locator(".sidebar").screenshot({ path: `${SHOTS}/sidebar-collapsed-dark.png` });
      await page.emulateMedia({ colorScheme: "light" });
      await settled(page);
      await page.locator(".sidebar").screenshot({ path: `${SHOTS}/sidebar-collapsed-light.png` });
      await page.emulateMedia({ colorScheme: "dark" });
    }

    // Shortcuts still navigate while collapsed.
    await page.keyboard.press("r");
    await expect(page).toHaveURL(/#\/schedules$/);
    await page.keyboard.press("t");
    await expect(page).toHaveURL(/#\/tasks$/);

    // The collapsed choice persists across reloads on this device.
    await page.reload();
    await online(page);
    await expect(nav).toHaveClass(/is-collapsed/);

    // Expanding restores the full labeled list.
    await nav.getByRole("button", { name: "Expand navigation" }).click();
    await expect(nav).not.toHaveClass(/is-collapsed/);
    expect((await nav.boundingBox())!.height).toBeGreaterThan(180);
  });
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("no badges show", async ({ page }) => {
    await open(page, "#/");
    await expect(badges(page).first()).toBeAttached();
    await expect(page.locator(".shows-keys")).toHaveCount(0);
    await expect(page.locator(".key-hint")).toHaveCount(0);
  });
});
