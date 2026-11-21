import { test } from "./helpers";
// A chat whose session reloads for new tools once it is idle (`reload_pending`): a quiet
// mark on its row and in its header, never a state of its own; plain words in Simple.
// The mock's Release notes waits on approval with it set. RELOAD_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const SHOTS = process.env.RELOAD_SHOTS;

async function open(page: Page, simple: boolean) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((simple) => {
    localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    localStorage.setItem("vendetta.simple", String(simple));
  }, simple);
  await page.goto("/#/");
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

async function shot(page: Page, name: string, ready = page.getByText("Updating tools", { exact: true }).first()) {
  if (!SHOTS) return;
  // The theme is read as the page loads: each scheme gets its own load, on the same route.
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.reload();
    await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
    await expect(ready).toBeVisible();
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${SHOTS}/${name}-${scheme}.png` });
  }
}

const row = (page: Page, title: string) => page.locator(".sidebar .row", { has: page.locator(".row__title", { hasText: title }) });

test.afterEach(async () => {
  await fetch(`${MOCK}/reset`);
});

test("Advanced: a glyph beside the name on the row and a chip in the header, the status untouched, gone once it reloads", async ({ page }) => {
  await open(page, false);
  const notes = row(page, "Release notes");
  const mark = notes.getByRole("img", { name: "Updating tools when idle" });
  await expect(mark).toBeVisible();
  await expect(mark).toHaveAttribute("title", /reloads for the new tools/);
  // Never a state: the row still says it needs approval.
  await expect(notes.locator(".row__status")).toHaveText("Approval required");
  await expect(row(page, "Checkout copy").getByRole("img", { name: "Updating tools when idle" })).toHaveCount(0);
  await notes.click();
  const head = page.getByRole("main", { name: "Release notes" }).locator(".chat__head");
  await expect(head.getByRole("img", { name: "Updating tools when idle" })).toContainText("Updating tools");
  await expect(head.locator(".chat__state")).toHaveText("Approval required");
  await shot(page, "advanced-row-header", mark);
  // Reloaded: both go.
  await fetch(`${MOCK}/reload-pending?topic=t3&off`);
  await expect(mark).toHaveCount(0);
  await expect(head.getByRole("img", { name: "Updating tools when idle" })).toHaveCount(0);
  // And a working chat that starts waiting shows it at once.
  await fetch(`${MOCK}/reload-pending?topic=t4`);
  await expect(row(page, "Checkout copy").getByRole("img", { name: "Updating tools when idle" })).toBeVisible();
});

const sizes = [
  { name: "desktop", use: { viewport: { width: 1280, height: 800 } } },
  { name: "phone", use: { hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 } },
];

for (const size of sizes) {
  test.describe(size.name, () => {
    test.use(size.use);
    test(`Simple says "Updating tools" in plain words on the row and in the header (${size.name})`, async ({ page }) => {
      await open(page, true);
      const notes = row(page, "Release notes");
      await expect(notes.getByText("Updating tools", { exact: true })).toBeVisible();
      // No jargon: the words and their tooltip never say idle, pending, or asleep.
      await expect(notes.locator(".reload-mark")).not.toHaveAttribute("title", /idle|pending|asleep/i);
      await expect(notes.getByRole("img", { name: "Updating tools when idle" })).toHaveCount(0);
      await shot(page, `simple-row-${size.name}`);
      if (size.name === "phone") await notes.tap();
      else await notes.click();
      const head = page.getByRole("main", { name: "Release notes" }).locator(".chat__head");
      const chip = head.getByRole("img", { name: "Updating tools", exact: true });
      await expect(chip).toContainText("Updating tools");
      await expect(chip).not.toHaveAttribute("title", /idle|pending|asleep/i);
      await shot(page, `simple-header-${size.name}`, chip);
    });
  });
}
