import { test } from "./helpers";
// A container project with no agents is on home the moment it is ready, on a phone and a desktop.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page) {
  await fetch(`${MOCK}/empty`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/#/");
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
}

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 }, touch: true },
  { name: "desktop", viewport: { width: 1280, height: 800 }, touch: false },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport, hasTouch: size.touch, isMobile: size.touch });

    test(`a new container project shows on home with no agents, building then running, and opens to New agent (${size.name})`, async ({ page }) => {
      await open(page);
      const press = (l: ReturnType<Page["locator"]>) => (size.touch ? l.tap() : l.click());
      await press(page.getByRole("button", { name: "More" }).first());
      await press(page.getByRole("menuitem", { name: "New project" }));
      const sheet = page.locator("dialog[open]");
      await sheet.getByRole("textbox", { name: "Project name" }).fill("groceries");
      await press(sheet.getByRole("button", { name: "Create" }));
      const home = page.locator(".sidebar");
      const project = home.getByRole("region", { name: "groceries" });
      // While its machine is made it is listed already, as building.
      await expect(project.getByLabel("Machine building")).toBeVisible();
      await expect(sheet.getByRole("button", { name: "Done" })).toBeVisible({ timeout: 10_000 });
      // The job's end rereads the projects: running, no agents, without a reload.
      await expect(project.getByLabel("Machine running")).toBeVisible();
      await expect(project.locator(".row")).toHaveCount(0);
      await press(sheet.getByRole("button", { name: "Done" }));
      // Its header opens the project, which offers New agent.
      await press(project.locator(".project__toggle"));
      const screen = page.getByRole("main", { name: "groceries" });
      await expect(screen.getByText("No agents")).toBeVisible();
      await press(screen.getByRole("button", { name: "New agent" }).first());
      await expect(page.getByRole("dialog", { name: "New chat" }).getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: groceries");
    });
  });
}
