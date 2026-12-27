import { test, online } from "./helpers";
// Shared chats on a phone: another person's photos and voice note whole on their cards, and pictures of notes between
// people, with NOTE_SHOTS; what notes do: src/ui/notes.test.tsx.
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
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  // On a phone the dot is in the chat list, out of view.
  await online(page);
}

const field = (page: Page) => page.getByLabel("Message", { exact: true });
const options = (page: Page) => page.getByRole("listbox", { name: "Mention" }).getByRole("option");
const WARNING = "Only people see this; the agent won't.";

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test("another person's photos and voice note are whole on their cards, and only their words fold", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 1000 });
  await open(page, "#/topic/ts2");
  const cards = page.getByRole("main", { name: "Shopping list" }).getByRole("group", { name: "From Ana", exact: true });
  const photo = cards.filter({ hasText: "This is what the fridge still has." });
  const note = cards.filter({ hasText: "six lemons for Saturday" });
  await expect(photo.locator("img")).toBeVisible();
  // Three wide to two high, as it was taken, inside its card.
  const [card, drawn] = [(await photo.boundingBox())!, (await photo.locator("img").boundingBox())!];
  expect(drawn.height).toBeGreaterThan(drawn.width * 0.6);
  expect(drawn.y).toBeGreaterThan(card.y);
  expect(drawn.y + drawn.height).toBeLessThan(card.y + card.height);
  await expect(note.getByRole("button", { name: /Play/ })).toBeInViewport({ ratio: 1 });
  for (const one of [photo, note]) await expect(one.getByRole("button", { name: "Show more" })).toHaveCount(0);
  // Long words fold, and what opens them stands right under them, over the photo she marked.
  const marked = cards.filter({ hasText: "Is this still good?" });
  const words = marked.getByText("Leave out what we have already.");
  const parts = [marked.locator(".origin__body"), marked.getByRole("button", { name: "Show more" }), marked.getByRole("button", { name: "Marked photo" })];
  const tops = await Promise.all(parts.map(async (part) => (await part.boundingBox())!.y));
  expect(tops).toEqual([...tops].sort((a, b) => a - b));
  const folded = (await parts[0].boundingBox())!.height;
  expect((await words.boundingBox())!.height).toBeGreaterThan(folded + 40);
  await parts[1].click();
  await expect(marked.getByRole("button", { name: "Show less" })).toBeVisible();
  expect((await parts[0].boundingBox())!.height).toBeGreaterThan(folded + 40);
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
