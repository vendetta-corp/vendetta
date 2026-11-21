import { test } from "./helpers";
// A person who is not the admin, in Advanced, makes a project as easily as in Simple:
// the home's ⋯ menu, the end of the home's list, and the end of New agent's projects.
// At iPhone size in Chrome and WebKit, and on a desktop.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

async function open(page: Page, setup: string[]) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  // Advanced, as the person switched it in Settings.
  await page.evaluate(() => {
    localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    localStorage.setItem("vendetta.simple", "false");
  });
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
}

const sizes = [
  { name: "phone", use: { hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 } },
  { name: "desktop", use: { viewport: { width: 1280, height: 800 } } },
];

for (const size of sizes) {
  test.describe(size.name, () => {
    test.use(size.use);
    const press = (l: ReturnType<Page["locator"]>) => (size.name === "phone" ? l.tap() : l.click());
    const made = (page: Page) => page.getByRole("dialog", { name: "New project" });

    test(`a person's Advanced home offers New project in its menu and at the end of its list (${size.name})`, async ({ page }) => {
      await open(page, ["/empty"]);
      const home = page.locator(".sidebar");
      await expect(home.getByRole("radio", { name: "History" })).toBeVisible();
      // Its ⋯ menu.
      await press(home.getByRole("button", { name: "More" }).first());
      await press(page.getByRole("menuitem", { name: "New project" }));
      await expect(made(page).getByRole("textbox", { name: "Project name" })).toBeVisible();
      // No "for whom": a person makes their own.
      await expect(made(page).getByText("Whose", { exact: true })).toHaveCount(0);
      await press(made(page).getByRole("button", { name: "Cancel" }));
      await expect(made(page)).toHaveCount(0);
      // The end of its list, in either layout.
      for (const layout of ["Tree", "Projects"]) {
        const toggle = home.getByRole("radio", { name: layout });
        if (await toggle.count()) await press(toggle);
        await press(home.locator(".list-end", { hasText: "New project" }));
        await expect(made(page)).toBeVisible();
        await press(made(page).getByRole("button", { name: "Cancel" }));
      }
    });

    test(`the new chat screen's projects end with New project in Advanced too (${size.name})`, async ({ page }) => {
      await open(page, ["/sharing?on"]);
      await press(page.getByRole("button", { name: "New agent" }).first());
      const screen = page.getByRole("dialog", { name: "New chat" });
      await press(screen.getByRole("button", { name: /^Project: / }));
      await press(screen.getByRole("button", { name: "New project…" }));
      await expect(made(page).getByRole("textbox", { name: "Project name" })).toBeVisible();
    });
  });
}
