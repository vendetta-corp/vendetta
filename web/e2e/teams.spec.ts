// The web client against the mock endpoint: managers and their teams, where only a browser's layout
// shows it: whether a name fits, what gives way beneath it, and how tags look.
// The rest: src/ui/teams.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

/** Opens the search from the chat list's box and types into it. */
async function searchFor(page: Page, text: string) {
  await page.getByRole("button", { name: "Search chats" }).click();
  await page.getByRole("dialog", { name: "Search" }).getByRole("combobox").fill(text);
}

/** A chat the search found, by its exact title. */
const found = (page: Page, title: string) => page.getByRole("dialog", { name: "Search" }).getByRole("option").filter({ has: page.locator(".switcher__title", { hasText: new RegExp(`^${title}$`) }) });

test("a manager's name keeps its row's first line at 1280 wide, its state mark before it and its second line below", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page);
  await fetch(`${MOCK}/retitle?topic=t2&title=${encodeURIComponent("Review team agents")}`);
  const manager = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Review team agents$/ }) });
  await expect(manager.locator(".row__glyph .state-dot")).toBeVisible();
  await expect(manager.locator(".row__team")).toHaveText(/^\d+ of \d+ working$/);
  // One button folds its team, and it doesn't stand at the row's end.
  await expect(manager.locator("[aria-expanded]")).toHaveCount(1);
  await expect(manager.locator(".team-fold")).toBeVisible();
  await expect(manager.locator(".row__end button")).toHaveCount(0);
  const title = await manager.locator(".row__title").evaluate((el) => ({ height: el.getBoundingClientRect().height, line: parseFloat(getComputedStyle(el).lineHeight), overflow: getComputedStyle(el).textOverflow }));
  expect(title.height).toBeLessThan(title.line * 1.5);
  expect(title.overflow).toBe("ellipsis");
  // The search shows a member's manager by name.
  await searchFor(page, "parity");
  await expect(found(page, "Web client parity")).toContainText("under Review team agents");
});

test("a chat's title bar gives a long name its whole first line, and says its manager beneath", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page, "#/topic/t1");
  const head = page.locator(".chat__head");
  const manager = head.locator(".chat__place .is-manager");
  await expect(manager).toContainText("under Fix the HUD resize");
  await fetch(`${MOCK}/retitle?topic=t1&title=${encodeURIComponent("Port the web client to every screen the app has, ".repeat(4).trim())}`);
  await expect(head.locator(".chat__about")).toHaveText(/^Port the web client/);
  await expect(manager).toContainText("under Fix the HUD resize");
  const fits = await head.evaluate((el) => {
    const [name, actions, place] = [".chat__name", ".chat__actions", ".chat__place"].map((s) => el.querySelector(s)!.getBoundingClientRect());
    return { height: el.getBoundingClientRect().height, clear: name.right <= actions.left + 0.5 && place.right <= actions.left + 0.5, below: place.top >= name.bottom - 1 };
  });
  expect(fits).toMatchObject({ clear: true, below: true });
  expect(fits.height).toBeLessThan(80);
  // Its menu, under it, begins with the whole name: over several lines, none of it cut or outside the window.
  await head.locator(".chat__about").click();
  const whole = page.locator(".menu .menu__name");
  await expect(whole).toHaveText("Port the web client to every screen the app has, ".repeat(4).trim());
  const shown = await whole.evaluate((el) => ({ cut: el.scrollWidth > el.clientWidth || el.scrollHeight > el.clientHeight, lines: el.clientHeight / parseFloat(getComputedStyle(el).lineHeight), selects: getComputedStyle(el).userSelect }));
  expect(shown).toMatchObject({ cut: false, selects: "text" });
  expect(shown.lines).toBeGreaterThan(2);
  const [menu, title] = [(await page.locator(".menu").boundingBox())!, (await head.locator(".chat__title").boundingBox())!];
  expect(Math.abs(menu.x - title.x)).toBeLessThanOrEqual(1);
  expect(menu.y).toBeGreaterThanOrEqual(title.y + title.height);
});

test("a muted manager's title bar has its state before its name and the bell right after it", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page, "#/topic/t13");
  const head = page.locator(".chat__head");
  await expect(head.locator(".state-dot")).toHaveCount(1);
  const [glyph, name, bell, line] = await Promise.all([".chat__glyph", "h1", ".muted-mark", ".chat__place"].map(async (s) => (await head.locator(s).boundingBox())!));
  expect(glyph.x + glyph.width).toBeLessThanOrEqual(name.x);
  expect(bell.x).toBeGreaterThanOrEqual(name.x + name.width);
  expect(bell.x - (name.x + name.width)).toBeLessThan(12);
  expect(line.y).toBeGreaterThanOrEqual(name.y + name.height - 1);
});

test("tags that are no buttons look like none: a project file's states are plain labels", async ({ page }) => {
  await open(page, "#/");
  const plain = async (selector: string) => {
    const el = page.locator(selector).first();
    await expect(el).toBeVisible();
    const style = await el.evaluate((e) => {
      const s = getComputedStyle(e);
      return { shadow: s.boxShadow, border: s.borderTopStyle === "none" || s.borderTopWidth === "0px", background: s.backgroundColor };
    });
    expect(style, selector).toEqual({ shadow: "none", border: true, background: "rgba(0, 0, 0, 0)" });
  };
  await page.evaluate(() => (location.hash = "#/project/billing"));
  await plain(".project-file__state");
});
