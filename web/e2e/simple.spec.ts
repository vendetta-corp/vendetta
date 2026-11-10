// Simple mode, the default on every device: chats by project, a project and a first message
// for a new agent, and none of models, managers, history, the overview, tasks, or schedules.
// At iPhone size in Chrome and WebKit, and on a desktop.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const SHOTS = process.env.SIMPLE_SHOTS;

// A fresh device: nothing stored, so Simple.
test.use({ storageState: { cookies: [], origins: [] } });

/** Opens the app paired, after the mock paths in `setup` (`/reset` first). */
async function open(page: Page, route = "#/", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
}

async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${test.info().project.name}-${page.viewportSize()!.width}-${name}.png` });
}

const sizes = [
  { name: "phone", use: { hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 } },
  { name: "desktop", use: { viewport: { width: 1280, height: 800 } } },
];

for (const size of sizes) {
  test.describe(size.name, () => {
    test.use(size.use);
    const phone = size.name === "phone";
    const press = (l: ReturnType<Page["locator"]>) => (phone ? l.tap() : l.click());

    test(`home is chats by project, nothing else (${size.name})`, async ({ page }) => {
      await open(page, "#/", ["/sharing?on"]);
      const home = page.locator(".sidebar");
      await expect(home.getByRole("region", { name: "muxscope", exact: true })).toBeVisible();
      for (const gone of ["Chats", "History"]) await expect(home.getByRole("radio", { name: gone })).toHaveCount(0);
      await expect(home.getByRole("radiogroup", { name: "Layout" })).toHaveCount(0);
      await expect(home.getByRole("button", { name: /Overview|Tasks|Schedules|Calendar/ })).toHaveCount(0);
      await expect(home.getByRole("button", { name: "Select agents" })).toHaveCount(0);
      // A manager's members are chats of their own in their project: no team tags or nesting.
      await expect(home.locator(".row--member, .team-tag--manager, .manager-mark")).toHaveCount(0);
      await expect(home.getByText("Manager", { exact: true })).toHaveCount(0);
      await shot(page, "home");
    });
  });
}
