import { test } from "./helpers";
// Notes between people in a shared chat (docs/app-protocol.md "Notes between people"),
// against the mock's sharing world (mock/sharing.ts): Ana shares recipes with this
// person, Georgi, and with Cara; "Meal plan" is one of its chats.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
/** A folder for the notes' pictures, when set. */
const SHOTS = process.env.NOTE_SHOTS;

async function open(page: Page, route: string) {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/sharing?on`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  // On a phone the dot is in the chat list, out of view.
  await expect(page.locator(".link-dot.link-online").first()).toBeAttached({ timeout: 15_000 });
}

const field = (page: Page) => page.getByLabel("Message", { exact: true });
const options = (page: Page) => page.getByRole("listbox", { name: "Mention" }).getByRole("option");
const WARNING = "Only people see this; the agent won't.";

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test("a shared chat's @ lists its people first; naming one sends a note, which shows as a card between people", async ({ page }) => {
  await open(page, "#/topic/ts1");
  // Ana's note from before Vendetta started names this person: headed for them, a step stronger.
  const fromAna = page.locator(".bubble--note", { hasText: "pick up the lentils" });
  await expect(fromAna.locator(".note__heading")).toHaveText("Ana to you");
  await expect(fromAna).toHaveClass(/is-for-me/);
  await expect(page.locator(".bubble--owner", { hasText: "pick up the lentils" })).toHaveCount(0);

  await field(page).click();
  await page.keyboard.type("@");
  // The chat's people come first, read as people, then what @ lists elsewhere.
  await expect(options(page).nth(0)).toContainText("Ana");
  await expect(options(page).nth(0).locator(".mention__detail")).toHaveText("Person");
  await expect(options(page).nth(1)).toContainText("Cara");
  await expect(options(page).nth(2).locator(".mention__detail", { hasText: /^Person$/ })).toHaveCount(0);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-people-first-desktop.png` });
  await page.keyboard.type("ca");
  await page.keyboard.press("Enter");
  await expect(field(page)).toHaveText("@Cara");
  await expect(page.getByText(WARNING)).toBeVisible();
  await page.keyboard.type("the shopping list is on the page now");
  const send = page.getByRole("button", { name: "Send note" });
  await expect(send).toBeEnabled();
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-warning-desktop.png` });
  await send.click();

  const mine = page.locator(".bubble--note", { hasText: "the shopping list is on the page now" });
  await expect(mine.locator(".note__heading")).toHaveText("You to Cara");
  await expect(mine).not.toHaveClass(/is-for-me/);
  // No delivery marks, and nothing went to the agent as a prompt.
  await expect(page.locator(".message--note").getByLabel(/^(Sending|Sent|Delivered|Accepted)$/)).toHaveCount(0);
  await expect(page.locator(".bubble--owner", { hasText: "the shopping list" })).toHaveCount(0);
  await expect(field(page)).toHaveText("");
  await expect(page.getByText(WARNING)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send note" })).toHaveCount(0);

  // A live note from Ana arrives the same way.
  await fetch(`${MOCK}/sharing/note?topic=ts1&text=${encodeURIComponent("@Georgi dinner is at eight.")}`);
  await expect(page.locator(".bubble--note.is-for-me", { hasText: "dinner is at eight" }).locator(".note__heading")).toHaveText("Ana to you");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-note-desktop.png` });
});

test("a note takes no attachments: the composer says so and holds Send", async ({ page }) => {
  await open(page, "#/topic/ts1");
  await page.locator("input[type=file]:not([accept])").setInputFiles({ name: "list.txt", mimeType: "text/plain", buffer: Buffer.from("rice") });
  await field(page).click();
  await page.keyboard.type("@Ana hi");
  await expect(page.getByText("Remove the attachments to send it as a note.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Send note" })).toBeDisabled();
  await page.getByRole("button", { name: "Remove list.txt" }).click();
  await expect(page.getByRole("button", { name: "Send note" })).toBeEnabled();
});

test("a chat no one else sees lists no people and shows no warning", async ({ page }) => {
  await open(page, "#/topic/t4");
  await field(page).click();
  await page.keyboard.type("@");
  await expect(options(page).first()).toBeVisible();
  await expect(page.locator(".mention__detail", { hasText: /^Person$/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.keyboard.type("Ana hi");
  await expect(page.getByText(WARNING)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeVisible();
});

test("on a phone: people first, the warning, and the note", async ({ page }) => {
  test.skip(!SHOTS, "pictures only");
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "#/topic/ts1");
  await field(page).click();
  await page.keyboard.type("@");
  await expect(options(page).nth(0)).toContainText("Ana");
  await page.screenshot({ path: `${SHOTS}/web-people-first-phone.png` });
  await page.keyboard.press("Enter");
  await page.keyboard.type("can you add basil to the list?");
  await expect(page.getByText(WARNING)).toBeVisible();
  await page.screenshot({ path: `${SHOTS}/web-warning-phone.png` });
  await page.getByRole("button", { name: "Send note" }).click();
  await expect(page.locator(".bubble--note", { hasText: "basil" }).locator(".note__heading")).toHaveText("You to Ana");
  // The draft goes once Vendetta took the note, which may be just after the note shows.
  await expect(field(page)).toHaveText("");
  await expect(page.getByText(WARNING)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send note" })).toHaveCount(0);
  await page.screenshot({ path: `${SHOTS}/web-note-phone.png` });
});
