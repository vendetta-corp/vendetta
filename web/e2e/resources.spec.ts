// The resources plugin's page against the mock's (docs/dev/plugin-ui-resources.md, mock/resources.ts):
// its nav entry's status and key, the hosts collapsed to their title lines, a host opened to its
// meters, sparklines, and tables, narrow columns left out on a phone, the single host open, and the
// Overview's Hosts row and notices opening the page.
import { type Page, expect } from "@playwright/test";
import { MOCK, test } from "./helpers";

/** Opens the app on fresh fixtures with the resources plugin on, its figures still unless `move`. */
async function open(page: Page, route: string, query = "variant=full&move=0") {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/resources?on=1&${query}`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 30_000 });
}

const resources = (page: Page) => page.getByRole("main", { name: "Resources" });
const host = (page: Page, name: string) => resources(page).locator(`[data-section="host:${name}"]`);

test.describe("on a computer", () => {
  test("the nav entry shows its status, F opens the page, and its hosts open to their figures", async ({ page }) => {
    await open(page, "#/settings");
    const nav = page.locator(".sidebar .nav-item", { hasText: "Resources" });
    // The status where the count goes, in the warning's tone, with its dot; the plugin's own key.
    await expect(nav.locator(".nav-item__status")).toHaveText("91%");
    await expect(nav.locator(".nav-item__status")).toHaveClass(/is-ask/);
    await expect(nav.locator(".nav-status__dot")).toBeVisible();
    await expect(nav.locator(".nav-item__count")).toHaveCount(0);
    await expect(nav).toHaveAttribute("aria-label", "Resources, 91%");
    // Settings lists its key, and can change it.
    const row = page.getByRole("region", { name: "Shortcuts" }).locator('[data-action="nav:resources/resources"]');
    await expect(row).toContainText("F");
    await row.getByRole("button", { name: "Change Resources" }).click();
    // G is Changes'; D is free.
    await page.keyboard.press("g");
    await expect(row.getByRole("alert")).toHaveText("G is already Changes.");
    await page.keyboard.press("d");
    await expect(row.locator(".shortcut__keys")).toContainText("D");
    await row.getByRole("button", { name: "Reset Resources" }).click();
    await expect(row.locator(".shortcut__keys")).toContainText("F");

    await page.goto("/#/");
    await expect(page.getByRole("main", { name: "Overview" })).toBeVisible();
    await page.keyboard.press("f");
    await expect(page).toHaveURL(/#\/p\/resources\/resources$/);
    await expect(nav).toHaveAttribute("aria-current", "page");
    await expect(resources(page).getByRole("heading", { name: "Resources" })).toBeVisible();
    await expect(resources(page).getByText("4 hosts · 1 needs attention")).toBeVisible();
    await expect(resources(page).locator(".dash-notice")).toHaveCount(3);

    // Each host is its title line: the warning's dot, its subtitle, and three compact meters.
    const arch = host(page, "arch");
    await expect(arch.locator(".ui-section__dot")).toHaveClass(/is-ask/);
    await expect(arch.locator(".ui-section__subtitle")).toContainText("16 cores");
    await expect(arch.locator(".ui-section__trailing .ui-meter.is-compact")).toHaveCount(3);
    await expect(arch.getByRole("meter", { name: "CPU" })).toHaveAttribute("aria-valuetext", "91%");
    await expect(arch.locator(".ui-section__body")).toHaveCount(0);
    // An unreachable host is its line alone, with nothing to open.
    const studio = host(page, "studio");
    await expect(studio.locator(".ui-section__subtitle")).toHaveText("Unreachable since 14:02");
    await expect(studio.getByRole("button")).toHaveCount(0);

    await arch.getByRole("button", { name: "arch" }).click();
    await expect(arch.getByRole("button", { name: "arch" })).toHaveAttribute("aria-expanded", "true");
    const body = arch.locator(".ui-section__body");
    await expect(body.getByRole("meter", { name: "Memory" })).toHaveAttribute("aria-valuetext", "56.1 / 61.0 GiB");
    await expect(body.locator(".ui-meter:not(.is-compact)")).toHaveCount(5);
    await expect(body.locator(".ui-spark__svg")).toHaveCount(4);
    // The CPU history has a gap: two runs of line.
    await expect(body.locator(".ui-spark", { hasText: "CPU" }).locator(".ui-spark__stroke")).toHaveCount(2);
    await expect(body.locator(".ui-spark.is-bars .ui-spark__bar")).toHaveCount(16);
    const agents = body.getByRole("region", { name: "Agents" });
    await expect(agents.getByRole("columnheader")).toHaveText(["Agent", "Project", "CPU", "Memory"]);
    await expect(agents.getByRole("row")).toHaveCount(5);
    // A stopped sandbox's row is dimmed.
    await expect(body.locator("tr.is-muted")).toContainText("website");
    // Opened stays open after leaving and coming back.
    await page.keyboard.press("o");
    await expect(page).not.toHaveURL(/resources/);
    await page.keyboard.press("f");
    await expect(host(page, "arch").locator(".ui-section__body")).toBeVisible();
    // A host with no agent in a scope says so.
    await host(page, "edge").getByRole("button", { name: "edge" }).click();
    await expect(host(page, "edge").getByText("No agent in a scope")).toBeVisible();
  });

  test("the Overview's Hosts row and its notices open Resources", async ({ page }) => {
    await open(page, "#/");
    const overview = page.getByRole("main", { name: "Overview" });
    const hosts = overview.locator(".dash-strip__part", { hasText: "Hosts" });
    await expect(hosts).toContainText("arch");
    await expect(hosts).toContainText("CPU 91% · RAM 92% · Disk 97%");
    // The warnings come before the other notices.
    await expect(overview.locator(".dash-notice").first()).toContainText("arch");
    await hosts.click();
    await expect(page).toHaveURL(/#\/p\/resources\/resources$/);
    await expect(resources(page).getByRole("heading", { name: "Resources" })).toBeVisible();
    await page.goto("/#/");
    await overview.locator(".dash-notice", { hasText: "Memory 92% used" }).click();
    await expect(page).toHaveURL(/#\/p\/resources\/resources$/);
  });

  test("one host is open; one being measured says so; figures move without moving their neighbours", async ({ page }) => {
    await open(page, "#/p/resources/resources", "variant=single&move=0");
    const arch = host(page, "arch");
    await expect(arch.locator(".ui-section__body")).toBeVisible();
    await expect(arch.getByRole("button")).toHaveCount(0);

    await fetch(`${MOCK}/resources?variant=measuring`);
    await expect(host(page, "arch").locator(".ui-section__subtitle")).toHaveText("Measuring…");
    await expect(page.locator(".sidebar .nav-item", { hasText: "Resources" }).locator(".nav-item__status")).toHaveCount(0);

    // Moving: a figure that changes keeps its width (tabular digits), so its meter's line holds still.
    await fetch(`${MOCK}/resources?variant=full&tick=0`);
    const cpu = host(page, "arch").locator(".ui-section__trailing").getByRole("meter", { name: "CPU" });
    await expect(cpu).toHaveAttribute("aria-valuetext", "91%");
    const before = await cpu.boundingBox();
    await fetch(`${MOCK}/resources?tick=3`);
    await expect(cpu).not.toHaveAttribute("aria-valuetext", "91%");
    expect(await cpu.boundingBox()).toEqual(before);
  });

  test("with the plugin off, nothing changes", async ({ page }) => {
    await open(page, "#/");
    await fetch(`${MOCK}/resources?on=0`);
    await expect(page.locator(".sidebar .nav-item", { hasText: "Resources" })).toHaveCount(0);
    await expect(page.getByRole("main", { name: "Overview" }).locator(".dash-strip__part", { hasText: "Hosts" })).toHaveCount(0);
  });
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("a host's meters go under its title, and narrow tables leave out their wide columns", async ({ page }) => {
    await open(page, "#/p/resources/resources");
    const arch = host(page, "arch");
    const title = await arch.locator(".ui-section__title").boundingBox();
    const trailing = await arch.locator(".ui-section__trailing").boundingBox();
    expect(trailing!.y).toBeGreaterThan(title!.y + title!.height);
    await arch.getByRole("button", { name: "arch" }).click();
    const agents = arch.getByRole("region", { name: "Agents" });
    await expect(agents.getByRole("columnheader")).toHaveText(["Agent", "CPU", "Memory"]);
    const sandboxes = arch.locator("table").last();
    await expect(sandboxes.getByRole("columnheader")).toHaveText(["Sandbox", "State", "CPU", "Memory"]);
  });
});
