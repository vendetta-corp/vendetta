import { MOCK, newAgent, online, open, test } from "./helpers";
// A group where a browser is needed: from making one to an agent's reply, on a phone and in a wide window. Its asks,
// agents and words: src/ui/group.test.tsx.
import { expect } from "@playwright/test";

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`makes a group, asks one of its agents and reads its reply (${size.name})`, async ({ page }) => {
      await open(page);
      expect((await fetch(`${MOCK}/groups`)).ok).toBe(true);
      await page.reload();
      await online(page);
      await newAgent(page);
      await page.locator(".new-chat__type").click();
      await page.getByRole("menuitemradio", { name: /^Group/ }).click();
      const making = page.getByRole("dialog", { name: "New group" });
      const picks = making.getByRole("list", { name: "Agents to pick from" }).getByRole("button", { disabled: false });
      await picks.nth(0).click();
      await picks.nth(1).click();
      const names = making.getByRole("textbox", { name: /^What the group calls / });
      await names.nth(0).fill("Ada");
      await names.nth(1).fill("Bo");
      const create = making.getByRole("button", { name: "Create the group" });
      await expect(create).toBeInViewport({ ratio: 1 });
      await create.click();

      const chat = page.getByRole("main", { name: "Ada, Bo" });
      await expect(chat.getByText("Bo joined")).toBeVisible();
      const field = page.getByRole("textbox", { name: "Message" });
      await field.click();
      await page.keyboard.type("@B");
      await expect(page.locator(".mention__name").first()).toHaveText("Bo");
      await page.locator(".mention__name").first().click();
      await page.keyboard.type("what is left?");
      await expect(field).toHaveText(/@Bo what is left\?/);
      await page.getByRole("button", { name: "Send", exact: true }).click();
      await expect(chat.locator(".ask-line__words")).toHaveText("Bo is answering");
      await expect(chat.getByText("Done: Bo what is left?")).toBeVisible();
      await expect(chat.locator(".writer__name")).toHaveText(["Bo"]);
      await expect(chat.locator(".ask-line")).toHaveCount(0);
      expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
    });
  });
}
