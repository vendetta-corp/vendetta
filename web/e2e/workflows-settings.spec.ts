// Settings → Workflows (docs/dev/plugin-ui-settings.md), the page the worker
// builds (src/workflows/page.rs) as the mock serves it from its fixture
// (mock/workflows.ts): a review's whole text, its Install asking where, an
// installed workflow's text by role, and the owner's own text edited in a
// multi-line field, sent with its lines.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const workflows = (page: Page) => page.getByRole("main", { name: "Workflows" });
const ask = (page: Page) => page.locator(".dialog--confirm");
const taken = async () => (await (await fetch(`${MOCK}/workflows-actions`)).json()) as { action: string; args: Record<string, unknown>; fields: Record<string, string> }[];

test.beforeEach(async () => {
  await fetch(`${MOCK}/workflows/on`);
});

test.afterEach(async () => {
  await fetch(`${MOCK}/workflows/reset`);
});

test("Settings opens Workflows: a review shows its whole text, and Install asks where, pinned to its commit", async ({ page }) => {
  await open(page, "#/settings");
  await page.getByTestId("settings-ui-vendetta-workflows").getByRole("button", { name: "Open Workflows" }).click();
  await expect(page).toHaveURL(/#\/p\/vendetta\/workflows$/);
  await expect(workflows(page).getByRole("heading", { name: "Workflows", level: 1 })).toBeVisible();
  const review = workflows(page).getByRole("region", { name: "To install: new", exact: true });
  await expect(review).toContainText("Waiting for you");
  await expect(review).toContainText("manager.md");
  await expect(review.locator(".ui-text.is-mono").first()).toContainText('name = "new"');
  await review.getByRole("button", { name: "Install", exact: true }).click();
  await ask(page).getByRole("textbox", { name: "Projects" }).fill("shop, web");
  await ask(page).getByRole("button", { name: "Install", exact: true }).click();
  await expect.poll(taken).toEqual([{ action: "install", args: { job: 2, commit: "b".repeat(40) }, fields: { projects: "shop, web" } }]);
  // An update shows what changed.
  await expect(workflows(page).getByRole("region", { name: "To update: careful", exact: true })).toContainText("+Review twice.");
});

test("an installed workflow opens to its text by role; the owner's text is edited with its lines", async ({ page }) => {
  await open(page, "#/p/vendetta/workflows");
  const careful = workflows(page).getByRole("region", { name: "careful", exact: true });
  await careful.getByRole("button", { name: "careful" }).click();
  await expect(careful).toContainText("Review first.");
  const members = careful.getByRole("listitem", { name: "Members", exact: true });
  await expect(members).toContainText("Your text");
  await members.getByRole("button", { name: "Edit" }).click();
  const text = ask(page).getByRole("textbox", { name: "Your text" });
  await expect(text).toHaveValue("Ask me first.");
  await text.press("Control+End");
  await text.press("Enter");
  await text.pressSequentially("Then merge.");
  await ask(page).getByRole("button", { name: "Save" }).click();
  await expect.poll(taken).toEqual([{ action: "add", args: { name: "careful", part: "member" }, fields: { text: "Ask me first.\nThen merge." } }]);
});
