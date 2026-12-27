// The chat switcher (Ctrl+K) opening a chat inside a folded project and team: its row scrolled
// into view, which needs a browser's layout. The rest: src/ui/switcher.test.tsx.
import { expect } from "@playwright/test";
import { open, row, test } from "./helpers";

test("a chat opened inside a folded project and team is shown selected in the list, and back lands on the one before", async ({ page }) => {
  await open(page, "#/topic/t4", { "mock.collapsedProjects": JSON.stringify(["g-mux"]), "mock.foldedTeams": JSON.stringify(["t2"]), projectLimit: "1" });
  await expect(row(page, "Web client parity")).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("web client");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  const shown = row(page, "Web client parity");
  await expect(shown).toHaveClass(/is-selected/);
  await expect(shown).toBeInViewport();
  // Its project and team stay unfolded.
  expect(await page.evaluate(() => [localStorage.getItem("vendetta.mock.collapsedProjects"), localStorage.getItem("vendetta.mock.foldedTeams")])).toEqual(["[]", "[]"]);
  await page.goBack();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(row(page, "Checkout copy")).toHaveClass(/is-selected/);
});
