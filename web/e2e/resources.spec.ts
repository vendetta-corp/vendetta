// The resources plugin's page against the mock's (docs/dev/plugin-ui-resources.md, mock/resources.ts):
// its layout. Where a phone puts a host's meters, and figures that move holding their width; the
// rest is in src/ui/resources.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, test, online } from "./helpers";

/** Opens the app on fresh fixtures with the resources plugin on, its figures still unless `move`. */
async function open(page: Page, route: string, query = "variant=full&move=0") {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/resources?on=1&${query}`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

const resources = (page: Page) => page.getByRole("main", { name: "Resources" });
const host = (page: Page, name: string) => resources(page).locator(`[data-section="host:${name}"]`);

test("a moving figure keeps its width, so its meter's line holds still", async ({ page }) => {
  await open(page, "#/p/resources/resources", "variant=single&move=0");
  // Moving: a figure that changes keeps its width (tabular digits), so its meter's line holds still.
  await fetch(`${MOCK}/resources?variant=full&tick=0`);
  const cpu = host(page, "arch").locator(".ui-section__trailing").getByRole("meter", { name: "CPU" });
  await expect(cpu).toHaveAttribute("aria-valuetext", "91%");
  const before = await cpu.boundingBox();
  await fetch(`${MOCK}/resources?tick=3`);
  await expect(cpu).not.toHaveAttribute("aria-valuetext", "91%");
  expect(await cpu.boundingBox()).toEqual(before);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("a host's meters go under its title", async ({ page }) => {
    await open(page, "#/p/resources/resources");
    const arch = host(page, "arch");
    const title = await arch.locator(".ui-section__title").boundingBox();
    const trailing = await arch.locator(".ui-section__trailing").boundingBox();
    expect(trailing!.y).toBeGreaterThan(title!.y + title!.height);
  });
});
