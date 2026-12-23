// Chat rows at every sidebar width: the title on one line, cut with an ellipsis before the icons at its end give way,
// the project's sandbox is left to its header, and nothing on a row is cut at its right edge.
import { type Page, expect } from "@playwright/test";
import { ALL_AROUND, MOCK, open, pressed, test } from "./helpers";

const TITLES = ["Master", "Quick invoice question", "acme-web site relaunch", "acme-web pricing copy", "acme-web offer import", "Checkout form"];

async function crowded(page: Page, width: number) {
  await page.setViewportSize({ width, height: 1400 });
  await open(page);
  await fetch(`${MOCK}/crowded`);
  await expect(page.locator(".sidebar .row", { hasText: "Checkout form" })).toBeVisible({ timeout: 20_000 });
}

/** Every row titled one of `titles`: its title on one line and at least 12 characters wide, and nothing past its edges. */
async function checkRows(page: Page, titles: string[]) {
  const rows = await page.evaluate((titles) => {
    const found = [...document.querySelectorAll<HTMLElement>(".sidebar .row")].filter((row) => titles.includes(row.querySelector(".row__title")?.textContent ?? ""));
    return found.map((row) => {
      const title = row.querySelector<HTMLElement>(".row__title")!;
      const box = row.getBoundingClientRect();
      const ch = parseFloat(getComputedStyle(title).fontSize) * 0.5;
      const outside = [...row.querySelectorAll<HTMLElement>(".row__body *")]
        .filter((el) => el.getClientRects().length && getComputedStyle(el).position !== "absolute")
        .filter((el) => {
          const r = el.getBoundingClientRect();
          return r.width > 0 && (r.right > box.right + 0.5 || r.left < box.left - 0.5);
        })
        .map((el) => el.className.toString());
      const cut = [...row.querySelectorAll<HTMLElement>(".row__end, .badge:not([data-count=\"1\"])")].filter((el) => el.scrollWidth > el.clientWidth + 1).map((el) => el.className.toString());
      return {
        title: title.textContent,
        wrapped: title.getBoundingClientRect().height > parseFloat(getComputedStyle(title).lineHeight) * 1.5,
        narrow: title.getBoundingClientRect().width + 1 < Math.min(12 * ch, title.scrollWidth),
        outside,
        cut,
      };
    });
  }, titles);
  expect(rows.map((r) => r.title).sort()).toEqual([...titles].sort());
  for (const row of rows) expect(row, row.title ?? "").toMatchObject({ wrapped: false, narrow: false, outside: [], cut: [] });
  // No sideways scroll anywhere in the list.
  expect(await page.locator(".sidebar .list").first().evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
}

// The narrowest sidebar (280px), a middle one, its widest at this size, a wide screen's, and a phone's.
for (const width of [1280, 1650, 1900, 2400, 390]) {
  test(`at ${width}px, every row keeps its title on one line and nothing past its edge, in the tree`, async ({ page }) => {
    test.slow();
    await crowded(page, width);
    await checkRows(page, TITLES);
    const group = page.locator(".sidebar section.group", { has: page.locator(".project", { hasText: "acme-web-company" }) });
    // The header marks the sandbox; its rows leave it out.
    await expect(group.locator(".project .sandbox-mark")).toBeVisible();
    await expect(group.locator(".row .sandbox-mark")).toHaveCount(0);
    // The unread count of the exited manager shows whole.
    await expect(group.locator(".row", { hasText: "acme-web offer import" }).locator(".badge")).toHaveText("13");
  });
}

test("a row has its state, its title, its bell and its age on one line, and where it runs beneath", async ({ page }) => {
  await crowded(page, 1280);
  const muted = page.locator(".sidebar .row", { hasText: "acme-web pricing copy" });
  await expect(muted.locator(".row__glyph .state-dot")).toBeVisible();
  // Muted says so by its bell; its words stay as readable as any.
  await expect(muted).toHaveClass(/is-muted/);
  await expect(muted.locator(".row__top .muted-mark")).toBeVisible();
  expect(await muted.locator(".row__body").evaluate((el) => Number(getComputedStyle(el).opacity))).toBe(1);
  const box = async (row: typeof muted, selector: string) => (await row.locator(selector).first().boundingBox())!;
  const title = await box(muted, ".row__title");
  const second = await box(muted, ".row__bottom");
  expect(second.y).toBeGreaterThanOrEqual(title.y + title.height - 2);
  // The unread count then the age, alone at the first line's end; every row's age ends at one edge.
  const unread = page.locator(".sidebar .row", { hasText: "acme-web offer import" });
  const [link, name, end, badge, time] = [await box(unread, ".row__link"), await box(unread, ".row__title"), await box(unread, ".row__end"), await box(unread, ".row__top .badge"), await box(unread, ".row__time")];
  expect(Math.abs(name.y + name.height / 2 - (end.y + end.height / 2))).toBeLessThan(4);
  expect(end.x + end.width).toBeGreaterThan(link.x + link.width - 60);
  expect(badge.x).toBeGreaterThanOrEqual(name.x + name.width);
  expect(time.x).toBeGreaterThanOrEqual(badge.x + badge.width);
  const ends = await page.locator(".sidebar .row--chat .row__time").evaluateAll((els) => els.map((el) => Math.round(el.getBoundingClientRect().right)));
  expect(new Set(ends).size).toBe(1);
  // A manager wears a chevron button beneath its title; clicking it folds its team, whose count the row keeps saying.
  const fold = unread.locator(".team-fold");
  await expect(fold).toBeVisible();
  const openBox = (await fold.boundingBox())!;
  expect(openBox.y).toBeGreaterThanOrEqual(name.y + name.height - 2);
  expect(await pressed(fold, 11)).toEqual(ALL_AROUND);
  await fold.click();
  await expect(fold).toHaveClass(/is-collapsed/);
  await expect(unread.locator(".row__team")).toHaveText(/\S/);
});

test("under the pointer a row's unread count and age give their place to its button, and stay while agents are chosen", async ({ page }) => {
  await crowded(page, 1280);
  const unread = page.locator(".sidebar .row", { hasText: "acme-web offer import" });
  const end = unread.locator(".row__end");
  await unread.hover();
  await expect(unread.locator(".row__more")).toHaveCSS("opacity", "1");
  await expect(end).toBeHidden();
  await page.mouse.move(900, 500);
  await expect(end).toBeVisible();
  await page.keyboard.press("x");
  await expect(page.getByRole("toolbar", { name: "Selected agents" })).toBeVisible();
  await unread.hover();
  await expect(unread.locator(".row__more")).toHaveCount(0);
  await expect(end).toBeVisible();
  await expect(end).toContainText("13");
});

test("a project's name stays whole while its links, its page's search box and the words beside its title give way", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/project/vendetta");
  const row = page.locator('.sidebar .project[data-project="vendetta"]');
  await expect(row.locator(".project__link")).toHaveCount(2);
  await expect(page.locator(".screen__head .screen__sub")).toHaveText(/working/);
  // Widths, with `name` for the project's and its page 660 pixels wide.
  const named = (name: string) =>
    page.evaluate((name) => {
      const row = document.querySelector<HTMLElement>('.sidebar .project[data-project="vendetta"]')!;
      const head = document.querySelector<HTMLElement>(".screen--project .screen__head")!;
      document.querySelector<HTMLElement>(".screen--project")!.style.cssText = "width: 660px; flex: none";
      const label = row.querySelector<HTMLElement>(".project__name")!;
      const title = head.querySelector("h1")!;
      label.textContent = title.textContent = name;
      const whole = (el: Element) => el.scrollWidth <= el.clientWidth;
      const links = row.querySelector(".project__links")!.getBoundingClientRect();
      // A link is in sight whole or not at all.
      const shown = [...row.querySelectorAll(".project__link")].map((el) => el.getBoundingClientRect()).filter((r) => r.top < links.bottom && r.bottom > links.top && r.right > links.left);
      return {
        label: whole(label),
        title: whole(title),
        counts: whole(row.querySelector(".project__counts")!),
        links: shown.length,
        cut: shown.filter((r) => r.left < links.left - 0.5).length,
        search: head.querySelector(".search")!.getBoundingClientRect().width,
        inside: head.lastElementChild!.getBoundingClientRect().right <= head.getBoundingClientRect().right,
      };
    }, name);
  expect(await named("shop")).toMatchObject({ label: true, title: true, counts: true, links: 2, cut: 0 });
  expect(await named("northwind-store")).toMatchObject({ label: true, title: true, counts: true, links: 1, cut: 0, search: 140, inside: true });
  // At any length between, no link is in sight in part.
  for (let length = 8; length < 36; length++) expect(await named("n".repeat(length)), `${length} letters`).toMatchObject({ counts: true, cut: 0 });
  // Longer than the row, the name alone is cut.
  expect(await named("northwind-storefront-checkout-service")).toMatchObject({ label: false, counts: true, links: 0, search: 140, inside: true });
});

test("collapsed projects sit tightly together without a host, and See all opens the project page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page);
  await fetch(`${MOCK}/fleet?on`);
  await fetch(`${MOCK}/on-workers`);
  await fetch(`${MOCK}/topics?group=g-mux&n=4`);
  await page.reload();
  await expect(page.locator('[data-link="online"]')).toBeAttached({ timeout: 20_000 });
  // A project's heading names no host.
  await expect(page.locator(".sidebar .project").filter({ hasText: /\b(vm|desk)\b/ })).toHaveCount(0);
  // See all N agents opens the project's page instead of expanding in place.
  const seeAll = page.locator('.sidebar section.group[aria-label="vendetta"] .see-all');
  await expect(seeAll).toHaveText(/^\s*See all \d+ agents$/);
  await seeAll.click();
  await expect(page).toHaveURL(/#\/project\/vendetta$/);
  const projectHead = (await page.locator(".screen--project .screen__head").boundingBox())!;
  const projectAgents = (await page.locator('.screen--project .project-group[aria-label="Agents"] h2').boundingBox())!;
  expect(projectAgents.y - (projectHead.y + projectHead.height)).toBeLessThan(120);
  // At 1280px, a project name keeps its full width before badges/labels like "toml invalid" or "stopped" shrink.
  const gardenName = page.locator('.sidebar section.group[aria-label="garden"] .project__name');
  await expect(gardenName).toBeVisible();
  expect(await gardenName.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  // Collapse two adjacent project groups by their chevrons without opening them, and verify their vertical gap is compact.
  const firstGroup = page.locator('.sidebar section.group[aria-label="peak-coach"]');
  const secondGroup = page.locator('.sidebar section.group[aria-label="groceries"]');
  await firstGroup.locator(".project__fold").scrollIntoViewIfNeeded();
  expect(await pressed(firstGroup.locator(".project__fold"), 15)).toEqual(ALL_AROUND);
  await firstGroup.locator(".project__fold").click();
  await secondGroup.locator(".project__fold").click();
  await expect(page).toHaveURL(/#\/project\/vendetta$/);
  const first = (await firstGroup.locator(".project").boundingBox())!;
  const second = (await secondGroup.locator(".project").boundingBox())!;
  expect(second.y - (first.y + first.height)).toBeLessThanOrEqual(8);
  // At phone widths the chevron takes a press anywhere in 44x44, its header no taller for it.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/#/");
  await expect(page.locator('[data-link="online"]')).toBeAttached({ timeout: 20_000 });
  const phoneFold = page.locator('.sidebar section.group[aria-label="peak-coach"] .project__fold');
  await phoneFold.scrollIntoViewIfNeeded();
  expect(await pressed(phoneFold, 21)).toEqual(ALL_AROUND);
  const phoneHead = (await page.locator('.sidebar section.group[aria-label="peak-coach"] .project').boundingBox())!;
  expect(phoneHead.height).toBeLessThanOrEqual(44);
});
