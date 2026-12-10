// How a nested team tree's disclosure sits on a narrow desktop, which needs a browser's layout.
// The Overview's level toggle, team trees, and Team working: src/ui/team-tree.test.tsx.
import { type Page, expect } from "@playwright/test";
import { open, test } from "./helpers";

const dash = (page: Page) => page.getByRole("main", { name: "Overview" });
const level = (page: Page) => dash(page).getByRole("radiogroup", { name: "All agents or Top level" });
const disclosure = (page: Page, title: string) => dash(page).getByRole("button", { name: new RegExp(`^Team of ${title}: `) });

test.describe("narrow desktop", () => {
  test.use({ viewport: { width: 1024, height: 800 } });

  test("a nested tree's disclosure keeps one line beside its chevron", async ({ page }) => {
    await open(page, "#/");
    await level(page).getByRole("radio", { name: "Top level" }).click();
    await disclosure(page, "Docs lead").click();
    const sub = disclosure(page, "API reference lead");
    await expect(sub).toHaveAccessibleName("Team of API reference lead: 2 members · 1 working");
    const box = (await sub.boundingBox())!;
    const chevron = (await sub.locator(".dash-tree__chevron").boundingBox())!;
    expect(box.height).toBeLessThan(30);
    expect(chevron.x - box.x).toBeLessThan(10);
  });
});
