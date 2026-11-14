// Shortcut hints: the sidebar's screens and chats show the letter jump mode reaches them by, the
// same jump mode puts there; the controls that keep keys show those. Settings turns them off,
// and a touch screen never shows them. HINT_SHOTS names a folder for pictures.
import { type Page, expect, test } from "@playwright/test";
import { open, row } from "./helpers";

const SHOTS = process.env.HINT_SHOTS;
const hint = (scope: ReturnType<Page["locator"]>) => scope.locator(".key-hint");

/** Enters jump mode, and pairs each sidebar hint's letter with the label jump mode gave its control. */
async function hintsAgainstJump(page: Page) {
  await page.keyboard.press("Alt+g");
  await expect(page.locator(".jump-hint").first()).toBeVisible();
  return page.locator(".sidebar .key-hint--jump:not(.jump-hint)").evaluateAll((els) =>
    els.map((el) => {
      // History's caption sits under the tabs, beside Chats: its owner is the History tab.
      const history = el.classList.contains("history-hint") ? [...document.querySelectorAll<HTMLElement>('.sidebar__views [role="radio"]')].find((r) => r.textContent?.trim() === "History") : undefined;
      const owner = history ?? el.closest(".row")?.querySelector<HTMLElement>(".row__link") ?? el.closest(".hinted")?.querySelector<HTMLElement>("button") ?? el.closest<HTMLElement>("button");
      return { hint: el.textContent!.trim().toLowerCase(), jump: owner?.dataset.jumpLabel, what: owner?.getAttribute("aria-label") ?? owner?.querySelector(".row__title")?.textContent };
    }),
  );
}

test.describe("on a computer", () => {
  test.use({ viewport: { width: 1600, height: 1000 } });

  test("the sidebar shows each screen's and chat's jump letter, the same jump mode uses", async ({ page }) => {
    await open(page, "#/topic/t4");
    const sidebar = page.locator(".sidebar");
    await expect(hint(sidebar.locator(".nav-item", { hasText: "Overview" }))).toHaveText("O");
    await expect(hint(sidebar.locator(".nav-item", { hasText: "Calendar" }))).toHaveText("C");
    await expect(hint(sidebar.locator(".nav-item", { hasText: "Tasks" }))).toHaveText("T");
    await expect(hint(sidebar.locator(".nav-item", { hasText: "Schedules" }))).toHaveText("R");
    await expect(hint(row(page, "Master").first())).toHaveText("M");
    await expect(sidebar.locator(".sidebar__head .hinted", { has: page.getByRole("button", { name: "New agent" }) }).locator(".key-hint")).toHaveText("N");
    // The chats take the rest, home row first; the search keeps its own keys.
    await expect(hint(row(page, "Release notes").first())).toHaveText("D");
    await expect(hint(sidebar.locator(".sidebar__search .search"))).toHaveText("Ctrl+Shift+K");
    // No keys that jump mode replaced show anywhere.
    for (const gone of ["Alt+O", "Alt+N", "Alt+J", "Alt+Shift+M", "Alt+Shift+2", "Alt+\\", "/"]) await expect(page.locator(".key-hint", { hasText: gone })).toHaveCount(0);
    await expect(sidebar.locator(".row-legend")).toHaveCount(0);
    if (SHOTS) {
      await page.locator(".sidebar").screenshot({ path: `${SHOTS}/hints-dark.png` });
      await page.emulateMedia({ colorScheme: "light" });
      await page.waitForTimeout(600);
      await page.locator(".sidebar").screenshot({ path: `${SHOTS}/hints-light.png` });
      await page.emulateMedia({ colorScheme: "dark" });
    }

    // Every letter a hint shows is the one jump mode puts on the same thing.
    const pairs = await hintsAgainstJump(page);
    expect(pairs.length).toBeGreaterThan(8);
    for (const p of pairs) expect(p.jump, p.what ?? "").toBe(p.hint);
    // While jump mode is on, only its labels show.
    await expect(page.locator(".sidebar .key-hint--jump:not(.jump-hint)").first()).toBeHidden();
    await page.keyboard.press("Escape");
    await expect(page.locator(".sidebar .key-hint--jump:not(.jump-hint)").first()).toBeVisible();

    // The message box: Esc while in it, its own keys once away.
    const composer = page.locator(".chat .composer__row");
    await page.locator(".chat .composer__field").focus();
    await expect(composer.locator(".key-hint:visible")).toHaveText("Esc");
    await page.keyboard.press("Escape");
    await expect(composer.locator(".key-hint:visible")).toHaveText("Alt+I");
  });

  test("letters stay put while nothing in the list changes, and move with it when it does", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(hint(row(page, "Release notes").first())).toHaveText("D");
    const before = await page.locator(".sidebar .row .key-hint--jump").allTextContents();
    expect(before.length).toBeGreaterThan(5);
    // Another chat opens, Tasks shows: the list is the same, and so are its letters.
    await row(page, "Product photos").click();
    await page.locator('.sidebar .nav-item[aria-label="Tasks"]').click();
    await page.waitForTimeout(300);
    expect(await page.locator(".sidebar .row .key-hint--jump").allTextContents()).toEqual(before);
    // A project folded away: what comes after it moves up to the letters freed.
    const training = (await hint(row(page, "Training coach").first()).textContent())!;
    await page.getByRole("button", { name: "Hide muxscope's agents" }).click();
    await expect(row(page, "Release notes")).toHaveCount(0);
    await expect(hint(row(page, "Training coach").first())).not.toHaveText(training);
    for (const p of await hintsAgainstJump(page)) expect(p.jump, p.what ?? "").toBe(p.hint);
    await page.keyboard.press("Escape");
  });

  test("Settings turns the hints off, and back on; jump mode works either way", async ({ page }) => {
    await open(page, "#/settings");
    await expect(page.locator(".sidebar .key-hint:visible").first()).toBeVisible();
    const toggle = page.getByRole("region", { name: "Shortcuts" }).getByRole("switch", { name: "Show shortcut hints" });
    await expect(toggle).toBeChecked();
    await toggle.click();
    await expect(page.locator(".key-hint")).toHaveCount(0);
    await page.keyboard.press("Alt+g");
    await expect(page.locator('.nav-item[data-jump="calendar"] .jump-hint')).toHaveText("C");
    await page.keyboard.press("Escape");
    await page.reload();
    await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(".key-hint")).toHaveCount(0);
    await page.getByRole("region", { name: "Shortcuts" }).getByRole("switch", { name: "Show shortcut hints" }).click();
    await expect(page.locator(".sidebar .key-hint:visible").first()).toBeVisible();
  });

  test("on a Mac the keys an action keeps read in symbols", async ({ page }) => {
    await page.addInitScript(() => Object.defineProperty(navigator, "platform", { get: () => "MacIntel" }));
    await open(page, "#/topic/t4");
    await expect(page.locator('.sidebar .nav-item[aria-label="Overview"] .key-hint')).toHaveText("O");
    await expect(page.locator(".sidebar__search .search .key-hint")).toHaveText("⌘⇧K");
  });
});

for (const width of [1600, 1280]) {
  test.describe(`at ${width} pixels`, () => {
    test.use({ viewport: { width, height: 900 } });

    test("nothing goes: every hint lies inside the sidebar, and none overlaps another", async ({ page }) => {
      await open(page, "#/topic/t4");
      await expect(hint(row(page, "Master").first())).toHaveText("M");
      await expect(page.locator(".sidebar__search .search .key-hint")).toBeVisible();
      const boxes = await page.locator(".sidebar .key-hint:visible").evaluateAll((els) => els.map((e) => e.getBoundingClientRect().toJSON() as DOMRect));
      const side = (await page.locator(".sidebar").boundingBox())!;
      for (const b of boxes) expect(b.right).toBeLessThanOrEqual(side.x + side.width + 0.5);
      for (let a = 0; a < boxes.length; a++)
        for (let b = a + 1; b < boxes.length; b++) {
          const x = boxes[a], y = boxes[b];
          const overlap = x.left < y.right - 0.5 && y.left < x.right - 0.5 && x.top < y.bottom - 0.5 && y.top < x.bottom - 0.5;
          expect(overlap, `${JSON.stringify(x)} and ${JSON.stringify(y)}`).toBe(false);
        }
    });
  });
}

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
