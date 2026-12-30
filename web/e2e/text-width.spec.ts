// What an agent writes takes the chat's whole width, at any window size: its paragraphs, headings,
// lists and quotes as its code, tables and thinking do.
import { expect } from "@playwright/test";
import { open, row, settled, test } from "./helpers";

for (const [width, height] of [[390, 844], [1280, 800], [1920, 1000], [2560, 1300], [3840, 2000]] as const) {
  test(`an agent's text fills the chat's column (${width} px)`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    // A phone shows a chat opened from its row.
    if (width < 600) {
      await open(page);
      await row(page, "Web client parity").first().locator(".row__title").click();
    } else await open(page, "#/topic/t1");
    const column = page.locator(".chat__column");
    const fills = async (selector: string) => {
      const block = column.locator(`.message--agent ${selector}`).first();
      await block.scrollIntoViewIfNeeded();
      await expect(block, selector).toBeVisible();
      const gap = await block.evaluate((el) => {
        const column = el.closest(".chat__column")!;
        return column.getBoundingClientRect().right - parseFloat(getComputedStyle(column).paddingRight) - el.getBoundingClientRect().right;
      });
      expect(Math.abs(gap), `${selector}: from its right edge to the column's`).toBeLessThan(1);
    };
    for (const block of [".md > p", ".md-heading", ".md-list", ".md blockquote", ".md-table", ".code", ".thinking"]) await fills(block);
    // Nothing is wider than its message, whose row would cut it off.
    expect(await column.locator(".bubble").evaluateAll((all) => all.filter((el) => el.scrollWidth > el.clientWidth).length)).toBe(0);
    if (process.env.E2E_SHOTS) {
      for (const colorScheme of ["dark", "light"] as const) {
        await page.emulateMedia({ colorScheme });
        for (const block of [".md-heading", ".thinking"]) {
          await column.locator(`.message--agent ${block}`).first().evaluate((el) => el.scrollIntoView({ block: "start" }));
          await settled(page);
          await page.screenshot({ path: `${process.env.E2E_SHOTS}/text-${width}-${colorScheme}-${block.replace(/\W/g, "")}.png` });
        }
      }
    }
  });
}

test("a voice message's words fill its card", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1000 });
  await open(page, "#/topic/t4");
  const words = page.locator(".message--owner .transcript p").first();
  await words.scrollIntoViewIfNeeded();
  await expect(words).toBeVisible();
  expect(await words.evaluate((el) => el.parentElement!.getBoundingClientRect().right - el.getBoundingClientRect().right)).toBeLessThan(1);
});
