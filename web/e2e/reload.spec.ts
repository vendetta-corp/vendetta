import { test, online } from "./helpers";
// A chat whose session reloads for new tools once it is idle (`reload_pending`): a line in its
// info window, never a state of its own, and nothing on its row.
// The mock's Release notes waits on approval with it set.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => {
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }]));
  });
  await page.goto("/#/");
  await page.reload();
  await online(page);
}

const row = (page: Page, title: string) => page.locator(".sidebar .row", { has: page.locator(".row__title", { hasText: title }) });

test.afterEach(async () => {
  await fetch(`${MOCK}/reset`);
});

test("a line in the info window, the status untouched, gone once it reloads; nothing on the row", async ({ page }) => {
  await open(page);
  const notes = row(page, "Release notes");
  await expect(notes).toBeVisible();
  await expect(notes).not.toContainText("new tools");
  await notes.click();
  const head = page.getByRole("main", { name: "Release notes" }).locator(".chat__head");
  await head.locator(".chat__about").click();
  await page.getByRole("menuitem", { name: "Details" }).click();
  const note = page.getByRole("dialog", { name: "About Release notes" }).getByText("Loads its new tools when it is idle");
  await expect(note).toBeVisible();
  // Never a state: the header still says it needs approval.
  await expect(head.locator(".state-dot")).toHaveAccessibleName("Approval required");
  // Reloaded: it goes.
  await fetch(`${MOCK}/reload-pending?topic=t3&off`);
  await expect(note).toHaveCount(0);
});
