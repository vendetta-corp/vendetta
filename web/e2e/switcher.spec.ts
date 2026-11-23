// The chat switcher (Ctrl+K): projects listed and opened, the last visited first, and the chat
// list showing where the app is: the shown chat's project and team unfolded, its row in view.
import { type Page, expect } from "@playwright/test";
import { open, row, test } from "./helpers";

const switcher = (page: Page) => page.getByRole("dialog", { name: "Jump to a chat" });
const titles = (page: Page) => switcher(page).getByRole("option").locator(".switcher__title");

test("nothing typed lists the chat visited before first and the one shown now second", async ({ page }) => {
  await open(page, "#/topic/t5");
  await row(page, "Checkout copy").click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await page.keyboard.press("Control+k");
  await expect(titles(page).nth(0)).toHaveText("Product photos");
  await expect(titles(page).nth(1)).toHaveText("Checkout copy");
  // Enter goes back, and again comes here.
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/topic\/t5$/);
  await page.keyboard.press("Control+k");
  await expect(titles(page).nth(0)).toHaveText("Checkout copy");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  // Visits outlive a reload.
  await page.reload();
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
  await page.keyboard.press("Control+k");
  await expect(titles(page).nth(0)).toHaveText("Product photos");
  await expect(titles(page).nth(1)).toHaveText("Checkout copy");
});

test("a project is listed, opens its page, and unfolds in the chat list", async ({ page }) => {
  await open(page, "#/topic/t1", { collapsedProjects: JSON.stringify(["acme-art.shop"]) });
  await expect(row(page, "Checkout copy")).toHaveCount(0);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("acme-art");
  const first = switcher(page).getByRole("option").first();
  await expect(first).toContainText("acme-art.shop");
  await expect(first).toContainText("Project");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/project\/acme-art\.shop$/);
  await expect(page.getByRole("main", { name: "acme-art.shop" })).toBeVisible();
  await expect(page.locator('.sidebar .project[data-project="acme-art.shop"] .project__toggle')).toHaveAttribute("aria-current", "page");
  await expect(row(page, "Checkout copy")).toBeVisible();
  // Visited, it is listed first with nothing typed, after the one shown now.
  await page.keyboard.press("Control+k");
  await expect(titles(page).nth(0)).toHaveText("Web client parity");
  await expect(titles(page).nth(1)).toHaveText("acme-art.shop");
});

test("a chat opened inside a folded project and team is shown selected in the list, and back lands on the one before", async ({ page }) => {
  await open(page, "#/topic/t4", { collapsedProjects: JSON.stringify(["vendetta"]), foldedTeams: JSON.stringify(["t2"]), projectLimit: "1" });
  await expect(row(page, "Web client parity")).toHaveCount(0);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("web client");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  const shown = row(page, "Web client parity");
  await expect(shown).toHaveClass(/is-selected/);
  await expect(shown).toBeInViewport();
  // Its project and team stay unfolded.
  expect(await page.evaluate(() => [localStorage.getItem("vendetta.collapsedProjects"), localStorage.getItem("vendetta.foldedTeams")])).toEqual(["[]", "[]"]);
  await page.goBack();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(row(page, "Checkout copy")).toHaveClass(/is-selected/);
});

test("the projects layout enters the shown chat's project", async ({ page }) => {
  await open(page, "#/topic/t4", { chatsLayout: JSON.stringify("projects") });
  await expect(row(page, "Checkout copy")).toHaveClass(/is-selected/);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("web client");
  await page.keyboard.press("Enter");
  await expect(row(page, "Web client parity")).toHaveClass(/is-selected/);
  await expect(page.locator(".sidebar .row", { hasText: "Checkout copy" })).toHaveCount(0);
});

test("the switcher works with storage that throws", async ({ page }) => {
  await page.addInitScript(() => {
    const { getItem, setItem } = Storage.prototype;
    Storage.prototype.getItem = function (key: string) {
      if (key === "vendetta.visits") throw new DOMException("denied", "SecurityError");
      return getItem.call(this, key);
    };
    Storage.prototype.setItem = function (key: string, value: string) {
      if (key === "vendetta.visits") throw new DOMException("full", "QuotaExceededError");
      return setItem.call(this, key, value);
    };
  });
  await open(page, "#/topic/t5");
  await row(page, "Checkout copy").click();
  await page.keyboard.press("Control+k");
  await expect(titles(page).nth(0)).toHaveText("Product photos");
  await expect(titles(page).nth(1)).toHaveText("Checkout copy");
});
