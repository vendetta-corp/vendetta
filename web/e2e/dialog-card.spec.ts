// Claude's own dialogs in its terminal as the chat's question card against the mock: no Cancel,
// a pick answers it once, and a reply to the card is its answer.
import { expect } from "@playwright/test";
import { MOCK, open, sentFrames, test } from "./helpers";

test("a confirmation dialog shows its options without Cancel, and a pick answers it once", async ({ page }) => {
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/ask?topic=t4&question=mods`);
  const card = page.locator(".question");
  await expect(card).toHaveCount(1);
  await expect(card.locator(".question__prompt")).toHaveText("Mods\nTurn on the mods Claude writes in this session?");
  await expect(card.locator(".question__step")).toHaveCount(0);
  await expect(card.getByRole("radio")).toHaveText([/How does this work\?/, /Turn them on/, /Not now.*New and changed mods load/]);
  await expect(card.locator(".question__actions")).toHaveCount(0);
  await expect(card.getByRole("button", { name: "Cancel" })).toHaveCount(0);
  await card.getByRole("radio", { name: /Not now/ }).click();
  await expect(page.locator(".toast")).toHaveText("Answer submitted.");
  await expect(card).toHaveCount(0);
  const answered = page.getByRole("region", { name: "Answered", exact: true });
  await expect(answered.locator(".answered__header")).toHaveText("Mods");
  await expect(answered.locator(".answered__choice")).toHaveText("Not now");
  await expect(page.locator(".message--agent", { hasText: "Carrying on." })).toBeVisible();
  expect(presses).toHaveLength(1);
  expect(presses[0]).toMatchObject({ topic: "t4", data: expect.stringMatching(/:pick-0:2$/) });
});

test("a reply to a confirmation dialog picks the option it names", async ({ page }) => {
  const sends = sentFrames(page, ["send"]);
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/ask?topic=t4&question=mods`);
  const row = page.locator(".message--agent").filter({ has: page.locator(".question") });
  const id = await row.getAttribute("data-message");
  await row.hover();
  await row.getByRole("button", { name: "Reply", exact: true }).click();
  await expect(page.getByLabel("Your answer", { exact: true })).toBeFocused();
  await page.keyboard.type("Turn them on");
  await page.keyboard.press("Enter");
  const answered = page.getByRole("region", { name: "Answered", exact: true });
  await expect(answered.locator(".answered__choice")).toHaveText("Turn them on");
  await expect(page.locator(".question")).toHaveCount(0);
  expect(sends).toHaveLength(1);
  expect(sends[0]).toMatchObject({ topic: "t4", text: "Turn them on", reply_to: id });
});

test("a reply to a one-field form dialog from the composer is its answer, bound to the card", async ({ page }) => {
  const sends = sentFrames(page, ["send"]);
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/ask?topic=t4&question=form`);
  const card = page.locator(".question");
  await expect(card.locator(".question__prompt")).toHaveText("linear\nWhich team should the issue go to?");
  await expect(card.getByRole("radio")).toHaveCount(0);
  await expect(card.locator(".question__actions").getByRole("button")).toHaveText(["Other / custom"]);
  const id = await page.locator(".message--agent").filter({ has: card }).getAttribute("data-message");
  await card.getByRole("button", { name: "Other / custom" }).click();
  await expect(page.getByLabel("Your answer", { exact: true })).toBeFocused();
  await expect(page.locator(".composer__reply")).toContainText("linear");
  await page.keyboard.type("Platform");
  await page.keyboard.press("Enter");
  const answered = page.getByRole("region", { name: "Answered", exact: true });
  await expect(answered.getByLabel("Custom answer")).toHaveText("Platform");
  await expect(card).toHaveCount(0);
  expect(presses).toHaveLength(1);
  expect(presses[0].data).toMatch(/:custom-0$/);
  expect(sends).toHaveLength(1);
  expect(sends[0]).toMatchObject({ topic: "t4", text: "Platform", reply_to: id });
});
