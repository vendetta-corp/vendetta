// The web client in a phone's browser, portrait: a fresh Muxscope with nothing in it,
// dialogs as sheets that fit, fields Safari does not zoom into, and no sideways scroll.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 });

/** Opens the app paired, on fixtures (`/reset`) or on a fresh instance of someone who is not the admin (`/empty`). */
async function open(page: Page, world: "reset" | "empty" = "reset", route = "#/") {
  await fetch(`${MOCK}/${world}`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
}

/** Requests of one type the page sends from now on. */
function sent(page: Page, type: string): Record<string, unknown>[] {
  const frames: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === type) frames.push(frame);
      } catch {
        // Binary frames are uploads.
      }
    }),
  );
  return frames;
}

/** The open sheet: on screen whole, the full width, resting on the bottom edge. */
async function expectSheet(page: Page) {
  const sheet = page.locator("dialog[open]").last();
  await expect(sheet).toBeVisible();
  // Its rise has ended.
  await expect.poll(() => sheet.evaluate((d) => d.getAnimations().length)).toBe(0);
  const box = (await sheet.boundingBox())!;
  expect(box.x).toBe(0);
  expect(box.width).toBe(390);
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(Math.round(box.y + box.height)).toBe(844);
  // A tap left the caret out of every field, so no keyboard covers the sheet.
  expect(await page.evaluate(() => document.activeElement?.tagName)).not.toBe("INPUT");
  return sheet;
}

async function noSidewaysScroll(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
}

test("on a fresh Muxscope, New agent offers to make a project, then starts an agent in it", async ({ page }) => {
  const creates = sent(page, "agents");
  await open(page, "empty");
  await expect(page.getByText("No agents yet")).toBeVisible();
  await page.getByRole("button", { name: "New agent" }).first().tap();
  let sheet = await expectSheet(page);
  await expect(sheet.getByRole("heading", { name: "New agent" })).toBeVisible();
  // Nothing to pick: the sheet says so and offers a project, never a dead end.
  await expect(sheet.getByText("No projects yet")).toBeVisible();
  await noSidewaysScroll(page);
  await sheet.getByRole("button", { name: "New project" }).tap();
  const made = await expectSheet(page);
  await expect(made.getByRole("heading", { name: "New container project" })).toBeVisible();
  // Safari zooms into a field under 16px when it takes the caret.
  const name = made.getByRole("textbox", { name: "Project name" });
  expect(parseFloat(await name.evaluate((e) => getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
  await name.tap();
  await name.fill("groceries");
  await made.getByRole("button", { name: "Create" }).tap();
  await expect(made.getByText("Ready")).toBeVisible();
  await expect(made.getByRole("button", { name: "Done" })).toBeVisible({ timeout: 10_000 });
  await made.getByRole("button", { name: "Done" }).tap();
  // Back on New agent, the new project is one to start in.
  sheet = await expectSheet(page);
  await expect(sheet.getByRole("heading", { name: "New agent" })).toBeVisible();
  await sheet.getByRole("option", { name: /groceries/ }).tap();
  await expect.poll(() => creates.find((f) => f.action === "create")?.args).toMatchObject({ project: "groceries", cwd: "/home/georgi/projects/groceries" });
});

test("New container project from the menu opens as a sheet a phone can fill in", async ({ page }) => {
  await open(page, "empty");
  await page.getByRole("button", { name: "More" }).tap();
  await page.getByRole("menuitem", { name: "New container project" }).tap();
  const sheet = await expectSheet(page);
  await expect(sheet.getByRole("heading", { name: "New container project" })).toBeVisible();
  for (const button of await sheet.locator(".dialog__foot .btn, .dialog__head .btn").all()) {
    const box = (await button.boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(44);
  }
  await noSidewaysScroll(page);
  await sheet.getByRole("button", { name: "Cancel" }).tap();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
});

test("New agent on a phone with projects: a sheet listing them, the search waiting for a tap", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const sheet = await expectSheet(page);
  await expect(sheet.getByRole("option", { name: /muxscope/ })).toBeVisible();
  const find = sheet.getByRole("combobox", { name: "Find a project" });
  expect(parseFloat(await find.evaluate((e) => getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
  await noSidewaysScroll(page);
});
