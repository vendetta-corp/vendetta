// The Overview's level toggle and team trees, and Team working everywhere an agent's state shows,
// against the mock: Docs lead and its sub-manager API reference lead are idle while Endpoint
// examples, beneath both, runs.
import { type Page, expect } from "@playwright/test";
import { MOCK, online, open, projectGroup, test, titled } from "./helpers";

const SHOTS = process.env.SHOTS;

const dash = (page: Page) => page.getByRole("main", { name: "Overview" });
const lane = (page: Page, name: string) => dash(page).getByRole("region", { name, exact: true });
const card = (page: Page, title: string) => dash(page).getByRole("group", { name: title, exact: true });
const level = (page: Page) => dash(page).getByRole("radiogroup", { name: "All agents or Top level" });
const disclosure = (page: Page, title: string) => dash(page).getByRole("button", { name: new RegExp(`^Team of ${title}: `) });
const tree = (page: Page, title: string) => dash(page).getByRole("group", { name: `Team of ${title}`, exact: true });
const focusedCard = (page: Page) => page.evaluate(() => document.activeElement?.getAttribute("aria-label"));

async function settled(page: Page) {
  await expect
    .poll(() => page.evaluate(() => document.getAnimations().filter((a) => a.playState === "running" && a.effect?.getTiming().iterations !== Infinity).length), { intervals: [100] })
    .toBe(0);
  await expect(page.locator(".dash-ghosts > *")).toHaveCount(0);
}

test.describe("desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("Top level shows the agents without a manager, each manager's team as a tree it opens two levels deep", async ({ page }) => {
    await open(page, "#/");
    // All agents: every card, the idle lead working through its team, and no trees.
    await expect(level(page).getByRole("radio", { name: "All agents" })).toHaveAttribute("aria-checked", "true");
    const working = lane(page, "Working");
    await expect(working.getByRole("group", { name: "Docs lead", exact: true }).getByRole("img", { name: "Team working" })).toBeVisible();
    await expect(working.getByRole("group", { name: "API reference lead", exact: true }).getByRole("img", { name: "Team working" })).toBeVisible();
    await expect(card(page, "Endpoint examples")).toBeVisible();
    await expect(card(page, "Changelog sweep")).toBeVisible();
    await expect(dash(page).locator(".dash-tree__toggle")).toHaveCount(0);
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-overview-all.png` });
    }

    await level(page).getByRole("radio", { name: "Top level" }).click();
    await expect(level(page).getByRole("radio", { name: "Top level" })).toHaveAttribute("aria-checked", "true");
    for (const title of ["Endpoint examples", "Changelog sweep", "API reference lead", "Web client parity"]) await expect(card(page, title)).toHaveCount(0);
    await expect(card(page, "Docs lead")).toBeVisible();
    // Those needing the owner stay, members or not; a view, not a filter, so nothing to clear.
    await expect(card(page, "Fix the HUD resize")).toBeVisible();
    await expect(dash(page).getByRole("group", { name: "Active filters" })).toHaveCount(0);

    // A manager card's meta stays one line: its tag beside the project, not stacked under a separator.
    for (const title of ["Docs lead", "Fix the HUD resize"]) {
      const height = async (selector: string) => (await card(page, title).locator(selector).boundingBox())!.height;
      expect(await height(".dash-card__meta")).toBeLessThan(1.5 * (await height(".dash-meta.is-project")));
    }
    // Docs lead's tree: four beneath it, two at work, closed until opened.
    const lead = disclosure(page, "Docs lead");
    await expect(lead).toHaveAccessibleName("Team of Docs lead: 4 members · 2 working");
    await expect(lead).toHaveAttribute("aria-expanded", "false");
    await lead.click();
    await expect(lead).toHaveAttribute("aria-expanded", "true");
    await expect(tree(page, "Docs lead").getByRole("group", { name: "Changelog sweep", exact: true })).toBeVisible();
    await expect(tree(page, "Docs lead").getByRole("group", { name: "API reference lead", exact: true })).toBeVisible();
    await expect(card(page, "Endpoint examples")).toHaveCount(0);
    const sub = disclosure(page, "API reference lead");
    await expect(sub).toHaveAccessibleName("Team of API reference lead: 2 members · 1 working");
    await sub.click();
    await expect(tree(page, "API reference lead").getByRole("group", { name: "Endpoint examples", exact: true })).toBeVisible();
    await expect(tree(page, "API reference lead").getByRole("group", { name: "Error codes table", exact: true })).toBeVisible();
    // Indented beneath its manager.
    const x = async (title: string) => (await card(page, title).boundingBox())!.x;
    expect(await x("API reference lead")).toBeGreaterThan(await x("Docs lead"));
    expect(await x("Endpoint examples")).toBeGreaterThan(await x("API reference lead"));
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-overview-top.png` });
    }

    // The view and the open trees stay on this device.
    await page.reload();
    await online(page);
    await expect(level(page).getByRole("radio", { name: "Top level" })).toHaveAttribute("aria-checked", "true");
    await expect(card(page, "Endpoint examples")).toBeVisible();

    // A search narrows the trees too; a tree with nothing passing has no disclosure.
    await page.keyboard.press("/");
    await page.keyboard.type("Checkout");
    await expect(card(page, "Checkout copy")).toBeVisible();
    await expect(dash(page).locator(".dash-tree__toggle")).toHaveCount(0);
    await dash(page).getByRole("searchbox", { name: "Search agents" }).fill("");
    await expect(disclosure(page, "Docs lead")).toBeVisible();

    // Clear keeps the view.
    await dash(page).getByRole("button", { name: "docs-site" }).click();
    await dash(page).getByRole("group", { name: "Active filters" }).getByRole("button", { name: "Clear" }).click();
    await expect(level(page).getByRole("radio", { name: "Top level" })).toHaveAttribute("aria-checked", "true");

    // Back to all: no trees, every card.
    await level(page).getByRole("radio", { name: "All agents" }).click();
    await expect(dash(page).locator(".dash-tree__toggle")).toHaveCount(0);
    await expect(card(page, "Endpoint examples")).toHaveCount(1);
  });

  test("arrows reach the open trees' cards, and Space opens and closes the focused card's tree", async ({ page }) => {
    await open(page, "#/");
    await level(page).getByRole("radio", { name: "Top level" }).click();
    await card(page, "Docs lead").focus();
    expect(await focusedCard(page)).toBe("Docs lead");
    await page.keyboard.press(" ");
    await expect(disclosure(page, "Docs lead")).toHaveAttribute("aria-expanded", "true");
    await page.keyboard.press("ArrowDown");
    await expect.poll(() => focusedCard(page)).toBe("Changelog sweep");
    await page.keyboard.press("ArrowDown");
    await expect.poll(() => focusedCard(page)).toBe("API reference lead");
    await page.keyboard.press(" ");
    await page.keyboard.press("ArrowDown");
    await expect.poll(() => focusedCard(page)).toBe("Endpoint examples");
    // Enter opens the tree card's chat.
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/#\/topic\/t14$/);
  });

  test("Team working shows in the chat list and the chat's header, and ends with the team's work", async ({ page }) => {
    await open(page, "#/");
    const lead = titled(projectGroup(page, "docs-site"), "Docs lead");
    await expect(lead.locator(".row__status")).toHaveText("Team working");
    // The team glyph at the mark's corner, in the running tone.
    await expect(lead.locator(".q-mark__state .state-dot.is-team.tone-live")).toBeVisible();
    if (SHOTS) {
      await projectGroup(page, "docs-site").scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${SHOTS}/web-chat-list.png` });
    }
    await lead.click();
    await expect(page.locator(".chat__state")).toHaveText("Team working");
    // Sending stays open: the manager itself is idle.
    await expect(page.getByRole("textbox", { name: /Message/ })).toBeEditable();
    // The last of the tree finishes: both leads are done.
    await fetch(`${MOCK}/state?topic=t14&state=idle`);
    await expect(page.locator(".chat__state")).toHaveText("Ready");
    await expect(lead.locator(".state-dot.is-team")).toHaveCount(0);
  });
});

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

test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });

  test("picks Top level in the filter sheet and opens a tree on the Working page", async ({ page }) => {
    await open(page, "#/");
    await page.getByRole("button", { name: "Overview" }).click();
    await dash(page).getByRole("button", { name: "Filter" }).click();
    const sheet = page.getByRole("dialog", { name: "Filter" });
    await sheet.getByRole("radio", { name: "Top level" }).click();
    await sheet.getByRole("button", { name: /Close/ }).click();
    await dash(page).getByRole("tab", { name: /Working/ }).click();
    await disclosure(page, "Docs lead").click();
    await expect(tree(page, "Docs lead").getByRole("group", { name: "API reference lead", exact: true })).toBeVisible();
  });
});
