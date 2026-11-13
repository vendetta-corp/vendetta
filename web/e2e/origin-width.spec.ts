// A card for a message someone else sent in the owner's place (From <agent>, a team
// update) spans the chat column exactly as an agent's reply does, header and Show more kept.
import { expect, test } from "@playwright/test";
import { open, row } from "./helpers";

for (const size of [
  { name: "desktop", viewport: { width: 1920, height: 1000 } },
  { name: "phone", viewport: { width: 390, height: 844 } },
]) {
  for (const chat of [
    { topic: "t1", title: "Web client parity", card: "From Fix the HUD resize" },
    { topic: "t2", title: "Fix the HUD resize", card: "Team update" },
  ]) {
    test(`${chat.card} is as wide as an agent's reply (${size.name})`, async ({ page }) => {
      await page.setViewportSize(size.viewport);
      // A phone shows a chat opened from its row.
      if (size.name === "phone") {
        await open(page);
        await row(page, chat.title).first().locator(".row__title").click();
      } else await open(page, `#/topic/${chat.topic}`);
      const column = page.locator(".chat__scroll");
      const card = column.getByRole("group", { name: chat.card, exact: true }).first();
      await card.scrollIntoViewIfNeeded();
      await expect(card).toBeVisible();
      const reply = column.locator(".message--agent .bubble--agent").first();
      await expect(reply).toBeAttached();
      if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/${chat.topic}-${size.name}.png` });
      const [c, r] = [(await card.boundingBox())!, (await reply.boundingBox())!];
      expect(Math.abs(c.x - r.x), "left edge").toBeLessThan(1);
      expect(Math.abs(c.x + c.width - (r.x + r.width)), "right edge").toBeLessThan(1);
    });
  }
}
