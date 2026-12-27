// The keyboard: a chat's message box takes the caret when it opens, the chat switcher, rebinding
// a shortcut in Settings and using it, and the cheat sheet.
import { type Page, expect } from "@playwright/test";
import { MOCK, keyShown, open, row, sentFrames, settled, test, showHistory } from "./helpers";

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
    // N, outside the box, starts a new chat.
    await page.keyboard.press("Escape");
    await page.keyboard.press("n");
    const dialog = page.getByRole("dialog", { name: /^New (agent|manager)$/ });
    await expect(dialog).toBeVisible();
    await page.keyboard.type("half a na");
    const typing = await page.evaluateHandle(() => document.activeElement!);
    expect(await dialog.evaluate((d, el) => d.contains(el), typing)).toBe(true);
    // A link, or a notification, opens another chat behind the dialog.
    await page.evaluate(() => (location.hash = "#/topic/t5"));
    await expect(page.getByRole("main", { name: "Product photos" })).toBeAttached();
    await settled(page);
    expect(await page.evaluate((el) => document.activeElement === el, typing)).toBe(true);
  });

  test("the switcher finds a chat by a few of its letters and opens it from the keyboard", async ({ page }) => {
    await open(page, "#/topic/t5");
    // The chat that spoke last comes first of those not visited here; the one shown is second.
    await fetch(`${MOCK}/say?topic=t3&text=${encodeURIComponent("Fresh news")}`);
    await page.keyboard.press("ControlOrMeta+k");
    const switcher = page.getByRole("dialog", { name: "Search" });
    await expect(switcher).toBeVisible();
    const input = switcher.getByRole("combobox", { name: "Chat, project, or message" });
    await expect(input).toBeFocused();
    // Every chat is listed, with its project, provider, and state.
    const listed = await switcher.getByRole("option").locator(".switcher__title").allTextContents();
    expect(listed.indexOf("Release notes")).toBeGreaterThanOrEqual(0);
    expect(listed.indexOf("Release notes")).toBeLessThan(listed.indexOf("Product photos"));
    await input.fill("chk cpy");
    const first = switcher.getByRole("option").first();
    await expect(first).toContainText("Checkout copy");
    await expect(first).toContainText("acme-art.shop");
    await expect(first.locator(".state-dot")).toHaveAccessibleName("Ready");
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
    await page.keyboard.press("ControlOrMeta+k");
    await page.keyboard.type("zzzz");
    await expect(page.getByRole("dialog", { name: "Search" })).toContainText("No matches");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog", { name: "Search" })).toHaveCount(0);
  });

  test("opening a chat from Cmd+K unfolds its project and team and scrolls the project header to the top", async ({ page }) => {
    // Use a height where the tree overflows so scrolling docs-site to the top is measurable.
    await page.setViewportSize({ width: 1280, height: 680 });
    await open(page, "#/topic/t4");
    const docsGroup = page.locator('.sidebar section.group[aria-label="docs-site"]');
    await docsGroup.locator(".team-fold").first().click();
    await docsGroup.locator(".project__fold").click();
    await expect(row(page, "Endpoint examples")).toHaveCount(0);
    await page.locator(".sidebar__list").evaluate((el) => (el.scrollTop = 0));

    await page.keyboard.press("ControlOrMeta+k");
    const switcher = page.getByRole("dialog", { name: "Search" });
    await switcher.getByRole("combobox", { name: "Chat, project, or message" }).fill("Endpoint examples");
    await expect(switcher.getByRole("option").first()).toContainText("Endpoint examples");
    await switcher.getByRole("combobox", { name: "Chat, project, or message" }).press("Enter");

    await expect(page.getByRole("main", { name: "Endpoint examples" })).toBeVisible();
    await settled(page);
    const listBox = (await page.locator(".sidebar__list").boundingBox())!;
    const headerBox = (await docsGroup.locator(".project").boundingBox())!;
    const targetRow = row(page, "Endpoint examples");
    await expect(targetRow).toBeVisible();
    const rowBox = (await targetRow.boundingBox())!;
    // The header is at the top, unless the list ends first: then it is scrolled as far as it goes.
    const atEnd = await page.locator(".sidebar__list").evaluate((el) => el.scrollTop + el.clientHeight >= el.scrollHeight - 2);
    if (!atEnd) expect(Math.abs(headerBox.y - listBox.y)).toBeLessThan(3);
    else expect(headerBox.y).toBeGreaterThanOrEqual(listBox.y - 1);
    expect(rowBox.y).toBeGreaterThanOrEqual(headerBox.y + headerBox.height - 1);
    expect(rowBox.y + rowBox.height).toBeLessThanOrEqual(listBox.y + listBox.height + 2);
  });

  test("Cmd+K ranks non-muted agents above muted ones in empty-query and on equally good matches", async ({ page }) => {
    await open(page, "#/topic/t4");
    // Empty query: Resumed audit (t6, newest activity at now-1m) is muted so unmuted chats rank above it.
    await page.keyboard.press("ControlOrMeta+k");
    const switcher = page.getByRole("dialog", { name: "Search" });
    const titles = () => switcher.getByRole("option").locator(".switcher__title").allTextContents();
    await expect.poll(async () => {
      const list = await titles();
      const muted = list.indexOf("Resumed audit");
      return list.includes("Release notes") && (muted === -1 || list.indexOf("Release notes") < muted);
    }).toBe(true);

    // Equal-tier query ("lead"): muted API reference lead (t13) gets a fresh message yet ranks below unmuted Docs lead & Billing lead.
    await page.keyboard.press("Escape");
    await fetch(`${MOCK}/say?topic=t13&text=${encodeURIComponent("Ping")}`);
    await page.keyboard.press("ControlOrMeta+k");
    await switcher.getByRole("combobox", { name: "Chat, project, or message" }).fill("lead");
    await expect.poll(async () => {
      const list = await titles();
      return list.includes("API reference lead")
        && list.indexOf("Docs lead") < list.indexOf("API reference lead")
        && list.indexOf("Billing lead") < list.indexOf("API reference lead");
    }).toBe(true);
    await page.keyboard.press("Escape");
  });

  test("the old Alt keys and the leader are gone: M goes to the Master alone", async ({ page }) => {
    await open(page, "#/topic/t5");
    for (const key of ["Alt+Shift+1", "Alt+o", "Alt+Shift+m", "Alt+j", "Alt+g"]) {
      await page.keyboard.press(key);
      await settled(page);
      await expect(page).toHaveURL(/#\/topic\/t5$/);
    }
    await page.keyboard.press("Escape");
    await page.keyboard.press("m");
    await expect(page).toHaveURL(/#\/topic\/master$/);
  });

  test("the letters the keys bind reach the worker, which gives pages theirs", async ({ page }) => {
    const sent = sentFrames(page, ["ui_keys"]);
    await open(page, "#/settings");
    const taken = () => (sent.at(-1)?.taken ?? []) as string[];
    // M is the Master's; F is the Resources page's letter, the worker's to give.
    await expect.poll(taken).toContain("m");
    expect(taken()).not.toContain("f");
    const master = page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="master"]');
    await master.getByRole("button", { name: "Change Master" }).click();
    await page.keyboard.press("Alt+m");
    await expect(master).toContainText(keyShown("Alt M", "⌥M"));
    await expect.poll(taken).not.toContain("m");
    await master.getByRole("button", { name: "Reset Master" }).click();
    await expect.poll(taken).toContain("m");
  });

  test("a shortcut rebound in Settings works at once, keeps after a reload, and refuses clashes", async ({ page }) => {
    await open(page, "#/settings");
    const panel = page.getByRole("region", { name: "Shortcuts" });
    const switcherRow = panel.locator('[data-action="switcher"]');
    await expect(switcherRow).toContainText(keyShown("Ctrl K", "⌘K"));
    await switcherRow.getByRole("button", { name: "Change Jump to a chat by name" }).click();
    await expect(switcherRow).toContainText("Press the keys");
    await page.keyboard.press("Alt+p");
    await expect(switcherRow).toContainText(keyShown("Alt P", "⌥P"));
    await expect(switcherRow.getByRole("button", { name: "Reset Jump to a chat by name" })).toBeVisible();
    // A key another action has, or the browser's own, is said so.
    const overview = panel.locator('[data-action="markRead"]');
    await overview.getByRole("button", { name: "Change Mark as read" }).click();
    await page.keyboard.press("Alt+ArrowDown");
    await expect(overview.getByRole("alert")).toHaveText(`${keyShown("Alt ↓", "⌥↓")} is already Next chat.`);
    await expect(overview).toContainText("Press the keys");
    await page.keyboard.press("ControlOrMeta+l");
    await expect(overview).toContainText("It replaces the browser's own: it goes to the address bar.");
    await overview.getByRole("button", { name: "Reset Mark as read" }).click();
    await expect(overview).toContainText(keyShown("Alt R", "⌥R"));
    await expect(overview.locator(".shortcut__note")).toHaveCount(0);

    await page.reload();
    await expect(page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="switcher"]')).toContainText(keyShown("Alt P", "⌥P"));
    await page.goto("/#/topic/t4");
    await expect(field(page)).toBeFocused();
    await page.keyboard.press("ControlOrMeta+k");
    await settled(page);
    await expect(page.getByRole("dialog", { name: "Search" })).toHaveCount(0);
    // From the message box too: the key has a modifier.
    await page.keyboard.press("Alt+p");
    await expect(page.getByRole("dialog", { name: "Search" })).toBeVisible();
    await page.keyboard.press("Escape");

    // Cleared, it does nothing; Reset all brings back every default.
    await page.goto("/#/settings");
    const row2 = page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="switcher"]');
    await row2.getByRole("button", { name: "Clear Jump to a chat by name" }).click();
    await expect(row2).toContainText("None");
    await page.getByRole("region", { name: "Shortcuts" }).getByRole("button", { name: "Reset all" }).click();
    await expect(row2).toContainText(keyShown("Ctrl K", "⌘K"));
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
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Jump to a chat by name" })).toContainText(keyShown("Ctrl K", "⌘K"));
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Mark as read" })).toContainText(keyShown("Alt Shift R", "⌥⇧R"));
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Overview" })).toContainText("O");
    await expect(sheet.locator(".cheat-sheet__row", { hasText: "Back" })).toContainText(keyShown("Backspace", "⌫"));
    await expect(sheet.locator(".cheat-sheet__row", { hasText: /^Send\s*Enter$/ })).toContainText("Enter");
    await sheet.getByRole("button", { name: "Change shortcuts" }).click();
    await expect(page).toHaveURL(/#\/shortcuts$/);
    await expect(page.getByRole("region", { name: "Shortcuts" })).toBeInViewport();
  });

  test("buttons and menus show no keys of their own", async ({ page }) => {
    await open(page, "#/topic/t4");
    await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menuitem", { name: "Search in chat" })).not.toContainText("/");
    await page.keyboard.press("Escape");
  });
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("opening a chat leaves the keyboard down", async ({ page }) => {
    await open(page);
    await row(page, "Checkout copy").click();
    await expect(field(page)).toBeVisible();
    await settled(page);
    await expect(field(page)).not.toBeFocused();
  });
});

test("Shift+Enter sends the open chat's message from anywhere but a text box", async ({ page }) => {
  const sends = sentFrames(page, ["send"]);
  await open(page, "#/topic/t4");
  const field = page.locator(".chat .composer__field");
  await expect(field).toBeFocused();
  const sent = (text: string) => page.locator(".chat .bubble", { hasText: text });
  // In the box, Shift+Enter is a new line, as ever.
  await page.keyboard.type("first line");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.type("second line");
  await expect(sent("second line")).toHaveCount(0);
  // From a button: the draft goes, as Send sends it; the button does nothing.
  await page.getByRole("button", { name: "Attach" }).focus();
  await page.keyboard.press("Shift+Enter");
  await expect(sent("second line")).toHaveCount(1);
  await expect(field).toHaveText("");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  // From the page itself.
  await field.focus();
  await page.keyboard.type("from the page");
  await field.evaluate((el) => (el as HTMLElement).blur());
  await page.keyboard.press("Shift+Enter");
  await expect(sent("from the page")).toHaveCount(1);
  // Nothing typed: nothing goes.
  expect(sends).toHaveLength(2);
  await page.keyboard.press("Shift+Enter");
  await settled(page);
  expect(sends).toHaveLength(2);
  // Another text box keeps its own Shift+Enter.
  await field.focus();
  await page.keyboard.type("kept for later");
  await showHistory(page);
  await page.getByLabel("Search history").focus();
  await page.keyboard.press("Shift+Enter");
  await settled(page);
  await expect(sent("kept for later")).toHaveCount(0);
  expect(sends).toHaveLength(2);
  // The cheat sheet says so.
  await page.locator("body").click({ position: { x: 5, y: 5 } }).catch(() => {});
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press("?");
  await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toContainText("Send the message, from anywhere but a text box");
});
