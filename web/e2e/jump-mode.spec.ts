// Jump mode: the leader puts a letter on every screen, project, chat, and button; the next key
// chooses one. Calendar keeps C; a chat's letter opens it; Escape and a stray key leave; the
// leader rebinds in Settings. JUMP_SHOTS names a folder for pictures, light and dark.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, row } from "./helpers";

const SHOTS = process.env.JUMP_SHOTS;
const chips = (page: Page) => page.locator(".jump-hint:not(.is-out)");
const chipOn = (page: Page, where: string) => page.locator(`${where} .jump-hint`);

test.describe("on a computer", () => {
  test("the leader, then C, opens the calendar; Escape and a stray key leave", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(page.locator(".chat .composer__field")).toBeFocused();
    // From the message box too: the leader has a modifier.
    await page.keyboard.press("Alt+g");
    await expect(chipOn(page, '.nav-item[data-jump="calendar"]')).toHaveText("C");
    await expect(chipOn(page, '.nav-item[data-jump="tasks"]')).toHaveText("T");
    await expect(page.locator(".history-hint.jump-hint")).toHaveText("H");
    await expect(chipOn(page, '.row__link[data-jump="master"]')).toHaveText("M");
    // Nothing was typed into the box.
    await expect(page.locator(".chat .composer__field")).toHaveText("");
    await page.keyboard.press("Escape");
    await expect(chips(page)).toHaveCount(0);
    // Escape left jump mode only: the chat is still open.
    await expect(page).toHaveURL(/#\/topic\/t4$/);

    await page.keyboard.press("Alt+g");
    await expect(chips(page).first()).toBeVisible();
    // A key no label has: nothing happens but leaving.
    await page.keyboard.press("/");
    await expect(chips(page)).toHaveCount(0);
    await expect(page.locator(".find")).toHaveCount(0);
    await expect(page).toHaveURL(/#\/topic\/t4$/);
    await expect(page.locator(".chat .composer__field")).toBeFocused();

    await page.keyboard.press("Alt+g");
    await page.keyboard.press("c");
    await expect(chips(page)).toHaveCount(0);
    await expect(page).toHaveURL(/#\/tasks$/);
    await expect(page.getByRole("radio", { name: "Calendar" })).toHaveAttribute("aria-checked", "true");

    // A click leaves it too, and does what it clicked.
    await page.keyboard.press("Alt+g");
    await expect(chips(page).first()).toBeVisible();
    await row(page, "Product photos").click();
    await expect(chips(page)).toHaveCount(0);
    await expect(page).toHaveURL(/#\/topic\/t5$/);
  });

  test("Escape with the message box focused cancels jump mode only, wherever the caret is", async ({ page }) => {
    await open(page, "#/topic/t4");
    const field = page.locator(".chat .composer__field");
    await expect(field).toBeFocused();
    for (const typed of ["", "a draft", "@", "/"]) {
      await field.focus();
      await page.keyboard.press("Control+a");
      await page.keyboard.press("Backspace");
      if (typed) await page.keyboard.type(typed);
      const before = (await field.textContent()) ?? "";
      const listOpen = await page.locator("#mention-list, #command-list, [role='listbox']").count();
      await page.keyboard.press("Alt+g");
      await expect(chips(page).first()).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(chips(page)).toHaveCount(0);
      // The box keeps the caret and its text; a list it had open stays open; the chat stays.
      await expect(field).toBeFocused();
      await expect(field).toHaveText(before);
      await expect(page.locator("#mention-list, #command-list, [role='listbox']")).toHaveCount(listOpen);
      await expect(page).toHaveURL(/#\/topic\/t4$/);
    }
    // A reply being written stays too: Escape there would drop it.
    await page.keyboard.press("Control+a");
    await page.keyboard.press("Backspace");
    const bubble = page.locator(".chat .bubble").last();
    await bubble.hover();
    await page.getByRole("main").getByRole("button", { name: "Reply" }).last().click();
    await expect(page.locator(".composer__reply")).toHaveCount(1);
    await field.focus();
    await page.keyboard.press("Alt+g");
    await expect(chips(page).first()).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator(".composer__reply")).toHaveCount(1);
    await expect(field).toBeFocused();
    // Half of a two-key label typed, Escape still leaves only jump mode.
    await page.setViewportSize({ width: 1280, height: 400 });
    await page.keyboard.press("Alt+g");
    const pair = await page.locator(".jump-hint").evaluateAll((els) => els.map((e) => e.textContent!.toLowerCase()).find((t) => t.length === 2));
    if (pair) {
      await page.keyboard.press(pair[0]);
      await expect(chips(page).first()).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(chips(page)).toHaveCount(0);
      await expect(field).toBeFocused();
    } else await page.keyboard.press("Escape");
  });

  test("the leader, then a chat's letter, opens that chat, scrolled into view", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 600 });
    await open(page, "#/");
    await page.keyboard.press("Alt+g");
    // Every chat in the list has one, those scrolled away too.
    const rows = page.locator(".sidebar__list a.row__link");
    const count = await rows.count();
    expect(count).toBeGreaterThan(3);
    await expect(page.locator(".sidebar__list a.row__link .jump-hint")).toHaveCount(count);
    const labels = await page.locator(".jump-hint").allTextContents();
    expect(new Set(labels).size).toBe(labels.length);
    for (const a of labels) for (const b of labels) if (a !== b) expect(b.startsWith(a)).toBe(false);
    if (SHOTS) {
      await page.setViewportSize({ width: 1280, height: 860 });
      await page.screenshot({ path: `${SHOTS}/jump-dark.png` });
      await page.emulateMedia({ colorScheme: "light" });
      await page.waitForTimeout(600);
      await page.screenshot({ path: `${SHOTS}/jump-light.png` });
      await page.emulateMedia({ colorScheme: "dark" });
    }
    const last = rows.last();
    const key = (await last.locator(".jump-hint").textContent())!.toLowerCase();
    const href = (await last.getAttribute("href"))!;
    for (const k of key) await page.keyboard.press(k);
    await expect(chips(page)).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`${href.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`));
    await expect(last).toBeInViewport();
    // The same chat keeps its letter next time.
    await page.keyboard.press("Alt+g");
    await expect(last.locator(".jump-hint")).toHaveText(key.toUpperCase());
    await page.keyboard.press("Escape");
  });

  test("the open screen's buttons get digits", async ({ page }) => {
    await open(page, "#/settings");
    const reset = page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="leader"]').getByRole("button", { name: "Change Jump mode: a key on everything" });
    await reset.scrollIntoViewIfNeeded();
    await page.keyboard.press("Alt+g");
    await expect(reset).toHaveAttribute("data-jump-label", /^[0-9]{1,2}$/);
    const key = (await reset.getAttribute("data-jump-label"))!;
    const chip = page.locator(`.jump-layer .jump-hint[data-jump="${key}"]`);
    await expect(chip).toBeVisible();
    // Where a hint would go on a button: a caption beneath it, centred.
    await expect(async () => {
      const [c, b] = [(await chip.boundingBox())!, (await reset.boundingBox())!];
      expect(Math.abs(c.x + c.width / 2 - (b.x + b.width / 2))).toBeLessThanOrEqual(1);
      expect(Math.abs(c.y - (b.y + b.height - 3))).toBeLessThanOrEqual(1);
    }).toPass({ timeout: 3000 });
    for (const k of key) await page.keyboard.press(k);
    await expect(page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="leader"]')).toContainText("Press the keys");
    await page.keyboard.press("Escape");
  });

  test("the leader rebinds in Settings, and the cheat sheet explains it", async ({ page }) => {
    await open(page, "#/settings");
    const panel = page.getByRole("region", { name: "Shortcuts" });
    const leader = panel.locator('[data-action="leader"]');
    await expect(leader).toContainText("Alt G");
    await expect(panel).toContainText("then the letter shown beside what you want");
    await leader.getByRole("button", { name: "Change Jump mode: a key on everything" }).click();
    await page.keyboard.press("Alt+k");
    await expect(leader).toContainText("Alt K");
    await expect(leader.locator(".shortcut__note")).toHaveCount(0);
    // The old key does nothing now; the new one jumps.
    await page.keyboard.press("Alt+g");
    await page.waitForTimeout(200);
    await expect(chips(page)).toHaveCount(0);
    await page.keyboard.press("Alt+k");
    await expect(chipOn(page, '.nav-item[data-jump="tasks"]')).toHaveText("T");
    await page.keyboard.press("t");
    await expect(page).toHaveURL(/#\/tasks$/);
    await page.keyboard.press("?");
    const sheet = page.getByRole("dialog", { name: "Keyboard shortcuts" });
    await expect(sheet).toContainText("Press Alt K, then the letter shown beside what you want");
    await expect(sheet.locator(".jump-legend")).toContainText("Calendar");
    await page.keyboard.press("Escape");
  });
});

// Escape with the message box focused, as hands and browsers really press it: each leaves
// jump mode only, and the box keeps the caret.
test.describe("Escape from the message box, with real timing", () => {
  const field = (page: Page) => page.locator(".chat .composer__field");

  async function leftWithCaret(page: Page, topic = "t4") {
    await expect(chips(page)).toHaveCount(0);
    await expect(page.locator("html.is-jumping")).toHaveCount(0);
    await expect(field(page)).toBeFocused();
    await expect(page).toHaveURL(new RegExp(`#/topic/${topic}$`));
  }

  async function enter(page: Page, topic = "t4") {
    await open(page, `#/topic/${topic}`);
    await expect(field(page)).toBeFocused();
    await page.keyboard.press("Alt+g");
    await expect(chips(page).first()).toBeVisible();
  }

  test("Alt still held from the leader when Escape goes down, and let go after it", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(field(page)).toBeFocused();
    await page.keyboard.down("Alt");
    await page.keyboard.press("g");
    await expect(chips(page).first()).toBeVisible();
    await page.keyboard.press("Escape");
    await page.keyboard.up("Alt");
    await leftWithCaret(page);
    // Alt let go only after Escape went down, Escape let go last.
    await page.keyboard.down("Alt");
    await page.keyboard.down("g");
    await page.keyboard.up("g");
    await expect(chips(page).first()).toBeVisible();
    await page.keyboard.down("Escape");
    await page.keyboard.up("Alt");
    await page.keyboard.up("Escape");
    await leftWithCaret(page);
  });

  for (const wait of [1200, 3200]) {
    test(`a ${wait / 1000} s wait in jump mode before Escape`, async ({ page }) => {
      await enter(page);
      await page.waitForTimeout(wait);
      await page.keyboard.press("Escape");
      await leftWithCaret(page);
    });
  }

  test("a reply arriving, and a running chat's working line ticking, while in jump mode", async ({ page }) => {
    await enter(page, "t1");
    await expect(page.locator(".chat")).toContainText(/Working|Running|·/);
    await page.waitForTimeout(1500);
    const response = await fetch(`${MOCK}/say?topic=t1&text=${encodeURIComponent("Pushed the fix.")}`);
    expect(response.ok).toBe(true);
    await expect(page.locator(".chat")).toContainText("Pushed the fix.");
    await page.waitForTimeout(600);
    await page.keyboard.press("Escape");
    await leftWithCaret(page, "t1");
  });

  test("a message box drawn anew while in jump mode gets the caret back", async ({ page }) => {
    await enter(page);
    // The node the caret was in goes; a new one stands in its place.
    await field(page).evaluate((el) => el.replaceWith(el.cloneNode(true)));
    await page.waitForTimeout(300);
    await page.keyboard.press("Escape");
    await leftWithCaret(page);
  });

  test("a browser extension that takes Escape first and blurs the box", async ({ page }) => {
    // Keyboard extensions listen before the page does: on Escape in a field they blur it and
    // keep the key, its release too, from everything after them.
    await page.addInitScript(() => {
      const keep = (e: KeyboardEvent) => {
        if (e.key !== "Escape") return;
        const active = document.activeElement as HTMLElement | null;
        if (e.type === "keydown" && active && active !== document.body) active.blur();
        e.stopImmediatePropagation();
      };
      window.addEventListener("keydown", keep, true);
      window.addEventListener("keyup", keep, true);
    });
    await enter(page);
    await page.waitForTimeout(500);
    await page.keyboard.press("Escape");
    await leftWithCaret(page);
  });
});

test("what is not a list's item keeps its letter between Chats and History", async ({ page }) => {
  await open(page, "#/topic/t4");
  const header = () =>
    page.locator(".sidebar :is(.sidebar__actions button, .sidebar__nav .nav-item, .sidebar__views [role='radio'])[data-jump-label]").evaluateAll((els) =>
      Object.fromEntries(
        els.map((el) => {
          const bare = el.cloneNode(true) as HTMLElement;
          for (const chip of bare.querySelectorAll("kbd")) chip.remove();
          return [el.getAttribute("aria-label") || bare.textContent!.trim() || bare.querySelector("[aria-label]")?.getAttribute("aria-label"), (el as HTMLElement).dataset.jumpLabel!];
        }),
      ),
    );
  await page.keyboard.press("Alt+g");
  await expect(page.locator(".jump-hint").first()).toBeVisible();
  const chats = await header();
  await page.keyboard.press("Escape");
  await page.getByRole("radio", { name: "History" }).click();
  await page.keyboard.press("Alt+g");
  await expect(page.locator(".jump-hint").first()).toBeVisible();
  const history = await header();
  await page.keyboard.press("Escape");
  expect(Object.keys(chats).length).toBeGreaterThan(8);
  // The layouts show on the Chats tab alone; everything both show has one letter, the same.
  for (const [name, label] of Object.entries(history)) {
    expect(label, name).toHaveLength(1);
    if (name in chats) expect(label, name).toBe(chats[name]);
  }
  expect(chats["Mark all as read"]).toBe("a");
  expect(chats["New agent"]).toBe("n");
  expect(chats["Chats"]).toBe("l");
  expect(history["History"]).toBe("h");
  expect(chats["Tree"]).toBe("u");
  expect(chats["Projects"]).toBe("p");
  for (const label of Object.values(chats)) expect(label, JSON.stringify(chats)).toHaveLength(1);
});
