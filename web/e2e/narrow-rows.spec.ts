// Chat rows in a narrow sidebar: each title stays whole (on two lines if it must) before any mark,
// the project's machine is left to its header, and nothing on a row is cut at its right edge.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const TITLES = ["Master", "Quick invoice question", "acme-web site relaunch", "acme-web pricing copy", "acme-web offer import", "Checkout form"];
const PROJECT = ["acme-web site relaunch", "acme-web pricing copy", "acme-web offer import", "Checkout form"];

async function crowded(page: Page, width: number) {
  await page.setViewportSize({ width, height: 1400 });
  await open(page);
  await fetch(`${MOCK}/crowded`);
  await expect(page.locator(".sidebar .row", { hasText: "Checkout form" })).toBeVisible({ timeout: 20_000 });
}

/** Every row titled one of `titles`: its title whole and at least 12 characters wide, and nothing past its edges. */
async function checkRows(page: Page, titles: string[]) {
  const rows = await page.evaluate((titles) => {
    const found = [...document.querySelectorAll<HTMLElement>(".sidebar .row")].filter((row) => titles.includes(row.querySelector(".row__title")?.textContent ?? ""));
    return found.map((row) => {
      const title = row.querySelector<HTMLElement>(".row__title")!;
      const box = row.getBoundingClientRect();
      const ch = parseFloat(getComputedStyle(title).fontSize) * 0.5;
      const outside = [...row.querySelectorAll<HTMLElement>(".row__body *")]
        .filter((el) => el.getClientRects().length && !el.closest(".row__where") && getComputedStyle(el).position !== "absolute")
        .filter((el) => {
          const r = el.getBoundingClientRect();
          return r.width > 0 && (r.right > box.right + 0.5 || r.left < box.left - 0.5);
        })
        .map((el) => el.className.toString());
      const cut = [...row.querySelectorAll<HTMLElement>(".row__marks, .row__end, .row__bottom, .row__time, .badge:not([data-count=\"1\"])")].filter((el) => el.scrollWidth > el.clientWidth + 1).map((el) => el.className.toString());
      return {
        title: title.textContent,
        clamped: title.scrollHeight > title.clientHeight + 1 || title.scrollWidth > title.clientWidth + 1,
        narrow: title.getBoundingClientRect().width + 1 < Math.min(12 * ch, title.scrollWidth),
        outside,
        cut,
      };
    });
  }, titles);
  expect(rows.map((r) => r.title).sort()).toEqual([...titles].sort());
  for (const row of rows) expect(row, row.title ?? "").toMatchObject({ clamped: false, narrow: false, outside: [], cut: [] });
  // No sideways scroll anywhere in the list.
  expect(await page.locator(".sidebar .list").first().evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
}

// The narrowest sidebar (280px), a middle one, its widest at this size, a wide screen's, and a phone's.
for (const width of [1280, 1650, 1900, 2400, 390]) {
  test(`at ${width}px, every row keeps its whole title and nothing past its edge, in the tree and a project`, async ({ page }) => {
    test.slow();
    await crowded(page, width);
    await page.locator(".exited-toggle", { hasText: "Show" }).click();
    await checkRows(page, TITLES);
    const group = page.locator(".sidebar section.group", { has: page.locator(".project", { hasText: "acme-web-company" }) });
    // The header marks the machine; its rows leave it out.
    await expect(group.locator(".project .machine-mark")).toBeVisible();
    await expect(group.locator(".row .machine-mark")).toHaveCount(0);
    // The unread count of the exited manager shows whole.
    await expect(group.locator(".row", { hasText: "acme-web offer import" }).locator(".badge")).toHaveText("13");

    await page.getByRole("radiogroup", { name: "Layout" }).getByRole("radio", { name: "Projects" }).click();
    await page.locator(".sidebar .project-row", { hasText: "acme-web-company" }).click();
    const agents = page.locator(".project-agents");
    await expect(agents.locator(".project .machine-mark")).toBeVisible();
    await expect(agents.locator(".row .machine-mark")).toHaveCount(0);
    await checkRows(page, PROJECT);
  });
}

test("a narrow row shows its marks as icons, and names them again when wide", async ({ page }) => {
  await crowded(page, 1280);
  const row = page.locator(".sidebar .row", { hasText: "acme-web pricing copy" });
  await expect(row.locator(".row__marks .shared-mark")).toBeVisible();
  await expect(row.locator(".row__marks .shared-mark__by")).toBeHidden();
  await expect(row.locator(".row__marks .muted-mark")).toBeVisible();
  await page.setViewportSize({ width: 2400, height: 1400 });
  await expect(row.locator(".row__marks .shared-mark__by")).toHaveText("1");
});
