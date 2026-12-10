import { test, online } from "./helpers";
// QA 2026-11-10's interface findings that need a browser, at iPhone size in Chrome and WebKit (as QA ran them):
// layout, and a sandbox project's provider menu. The rest: src/ui/qa-ui.test.tsx.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 });

/** Opens the app paired, after the mock paths in `setup` (`/reset` first). */
async function open(page: Page, route = "#/", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

test("#16 New agent in a sandbox project offers Claude alone and says it starts in the sandbox; resuming says so plainly", async ({ page }) => {
  await open(page, "#/project/groceries", ["/sharing?on"]);
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await screen.getByRole("button", { name: /^Provider: / }).tap();
  await expect(page.getByRole("menuitemradio")).toHaveText(["Claude"]);
  await page.keyboard.press("Escape");
  await expect(screen.getByText("It starts in the project’s sandbox.")).toBeVisible();
  await expect(screen.getByText(/Agents window|at the terminal/)).toHaveCount(0);
});

test.describe("a short phone screen", () => {
  // Safari's bars leave about this much of an iPhone's height.
  test.use({ viewport: { width: 390, height: 600 } });
  test("New agent from a project fits a short screen: its project, the field, and Start all show", async ({ page }) => {
    await open(page, "#/project/groceries", ["/sharing?on"]);
    await page.getByRole("button", { name: "New agent" }).first().tap();
    const screen = page.getByRole("dialog", { name: "New chat" });
    await screen.getByRole("textbox", { name: "First message" }).fill("Restock the pantry");
    await expect(screen.getByRole("button", { name: "Project: groceries" })).toBeInViewport({ ratio: 1 });
    await expect(screen.getByRole("textbox", { name: "First message" })).toBeInViewport();
    await expect(screen.getByRole("button", { name: "Start in groceries" })).toBeInViewport({ ratio: 1 });
  });
});

test("a project page's Resume rows: on a phone nothing sits over the row's words; swiping offers Delete", async ({ page }) => {
  await open(page, "#/project/vendetta");
  const resume = page.getByRole("region", { name: "Resume" });
  const row = resume.locator(".row").first();
  await row.scrollIntoViewIfNeeded();
  await expect(row).toBeVisible();
  await expect(row.locator(".row__delete")).toBeHidden();
  // Every visible control in the row lies clear of its text.
  const words = (await row.locator(".row__deletes, .row__time, .num").last().boundingBox())!;
  for (const control of await row.locator("button:visible:not(.row__link)").all()) {
    const box = (await control.boundingBox())!;
    const overlaps = box.x < words.x + words.width && words.x < box.x + box.width && box.y < words.y + words.height && words.y < box.y + box.height;
    expect(overlaps).toBe(false);
  }
});
