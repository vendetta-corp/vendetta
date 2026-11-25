// Shortcut hints: the sidebar's screens and chats show the letter jump mode reaches them by, the
// same jump mode puts there; the controls that keep keys show those. Settings turns them off,
// and a touch screen never shows them. HINT_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";
import { open, row, test } from "./helpers";

const SHOTS = process.env.HINT_SHOTS;
const hint = (scope: ReturnType<Page["locator"]>) => scope.locator(".key-hint");

type Box = { x: number; y: number; width: number; height: number };
const chipsOf = (page: Page, selector: string) =>
  page.locator(selector).evaluateAll((els) =>
    els.map((el) => ({ key: (el as HTMLElement).dataset.jumpFor!, text: el.textContent!.trim().toLowerCase(), jump: (el as HTMLElement).dataset.jump, box: el.getBoundingClientRect().toJSON() as Box })),
  );

/**
 * Enters jump mode, and pairs each sidebar hint chip, as it showed before, with the label jump
 * mode put on the same thing: its letter, and where it sits.
 */
async function hintsAgainstJump(page: Page, before?: Awaited<ReturnType<typeof chipsOf>>) {
  // Once the sidebar is still: counts that come in late move the hints beside them.
  if (!before) {
    let last = "";
    await expect(async () => {
      before = await chipsOf(page, ".sidebar .key-hint--jump[data-jump-for]");
      const now = JSON.stringify(before);
      const same = now === last;
      last = now;
      await page.waitForTimeout(150);
      expect(same).toBe(true);
    }).toPass({ timeout: 5000 });
  }
  await page.keyboard.press("Alt+g");
  await expect(page.locator(".jump-hint").first()).toBeVisible();
  const during = await chipsOf(page, ".sidebar .jump-hint[data-jump-for]");
  return before!.map((b) => ({ ...b, during: during.find((d) => d.key === b.key) }));
}

/** Each label has its hint's letter, in its hint's place, the same size. */
function samePlaces(pairs: Awaited<ReturnType<typeof hintsAgainstJump>>) {
  for (const p of pairs) {
    expect(p.during, p.key).toBeDefined();
    expect(p.during!.jump, p.key).toBe(p.text);
    for (const side of ["x", "y", "width", "height"] as const) expect(Math.abs(p.during!.box[side] - p.box[side]), `${p.key} ${side}`).toBeLessThanOrEqual(0.5);
  }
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
    // The list takes the rest, home row first: F is Chats' header, right below the Master; the search keeps its own keys.
    await expect(hint(row(page, "Release notes").first())).toHaveText("J");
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

    // Every letter a hint shows is the one jump mode puts on the same thing, in the same place.
    const pairs = await hintsAgainstJump(page);
    expect(pairs.length).toBeGreaterThan(8);
    samePlaces(pairs);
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
    await expect(hint(row(page, "Release notes").first())).toHaveText("J");
    const before = await page.locator(".sidebar .row .key-hint--jump").allTextContents();
    expect(before.length).toBeGreaterThan(5);
    // Another chat opens, Tasks shows: the list is the same, and so are its letters.
    await row(page, "Product photos").click();
    await page.locator('.sidebar .nav-item[aria-label="Tasks"]').click();
    await page.waitForTimeout(300);
    expect(await page.locator(".sidebar .row .key-hint--jump").allTextContents()).toEqual(before);
    // A project folded away: what comes after it moves up to the letters freed.
    const training = (await hint(row(page, "Training coach").first()).textContent())!;
    await page.getByRole("button", { name: "Hide vendetta's agents" }).click();
    await expect(row(page, "Release notes")).toHaveCount(0);
    await expect(hint(row(page, "Training coach").first())).not.toHaveText(training);
    // The rows below slide up into the room: read where hints sit once they have.
    await page.waitForTimeout(600);
    samePlaces(await hintsAgainstJump(page));
    await page.keyboard.press("Escape");
  });

  test("Settings turns the hints off, and back on; jump mode works either way, its labels where the hints were", async ({ page }) => {
    await open(page, "#/settings");
    await expect(page.locator(".sidebar .key-hint:visible").first()).toBeVisible();
    await page.waitForTimeout(300);
    const hinted = await chipsOf(page, ".sidebar .key-hint--jump[data-jump-for]");
    const toggle = page.getByRole("region", { name: "Shortcuts" }).getByRole("switch", { name: "Show shortcut hints" });
    await expect(toggle).toBeChecked();
    await toggle.click();
    await expect(page.locator(".key-hint")).toHaveCount(0);
    await page.waitForTimeout(300);
    const pairs = await hintsAgainstJump(page, hinted);
    expect(pairs.length).toBeGreaterThan(8);
    samePlaces(pairs);
    await expect(page.locator('.nav-item[data-jump="calendar"] .jump-hint')).toHaveText("C");
    await page.keyboard.press("Escape");
    await expect(page.locator(".key-hint")).toHaveCount(0);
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
      // Only what shows: the list scrolls to the open chat, clipping the rows above it.
      const boxes = await page.locator(".sidebar .key-hint:visible").evaluateAll((els) =>
        els
          .filter((e) => {
            const r = e.getBoundingClientRect();
            for (let p = e.parentElement; p; p = p.parentElement) {
              if (!/(auto|scroll|hidden)/.test(getComputedStyle(p).overflowY)) continue;
              const c = p.getBoundingClientRect();
              if (r.bottom <= c.top || r.top >= c.bottom) return false;
            }
            return true;
          })
          .map((e) => e.getBoundingClientRect().toJSON() as DOMRect),
      );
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
