// Question-card answer and cancel presses; kept apart from chat-flow.spec.ts while quarantined (#1551) for a lost first press on CI.
import { expect } from "@playwright/test";
import { open, test } from "./helpers";

test("answers a question card with the router's own button", async ({ page }) => {
  await open(page, "#/topic/t2");
  const card = page.locator(".question");
  await expect(card.getByText("Where should the HUD anchor?")).toBeVisible();
  await expect(card.getByText("recommended")).toBeVisible();
  await card.getByRole("radio", { name: /Top right/ }).click();
  await expect(page.locator(".toast")).toHaveText("Answer submitted.");
  await expect(card).toHaveCount(0);
  // The answer's card stands for the menu, and opens to what it asked.
  await expect(page.getByRole("region", { name: "Question answered", exact: true })).toHaveCount(0);
  const answered = page.getByRole("region", { name: "Answered", exact: true });
  await answered.getByRole("button", { name: /^You answered/ }).click();
  await expect(answered.locator(".answered__choice")).toHaveText("Top right");
  await answered.getByRole("button", { name: "Show what was asked" }).click();
  await expect(answered.locator(".asked__prompt")).toContainText("Where should the HUD anchor?");
  await answered.getByRole("button", { name: "Hide what was asked" }).click();
  await expect(answered.locator(".asked__page")).toHaveCount(0);
  await expect(page.locator(".message--agent", { hasText: "anchoring it top right" })).toBeVisible();
});

test("cancels a question: one cancelled card that holds what was asked, without the text", async ({ page }) => {
  await open(page, "#/topic/t2");
  await page.locator(".question").getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator(".toast")).toHaveText("Question cancelled.");
  await expect(page.locator(".question")).toHaveCount(0);
  const card = page.getByRole("region", { name: "Question cancelled", exact: true });
  await expect(card).toHaveCount(1);
  await expect(card).toHaveClass(/is-cancelled/);
  await expect(card.locator(".quiet-line")).toHaveText("Question cancelledWhere should the HUD anchor?");
  await expect(card.locator(".answered__answer")).toHaveCount(0);
  await card.getByRole("button", { name: "Show what was asked" }).click();
  await expect(card.locator(".asked__page")).toHaveCount(1);
  await expect(page.getByRole("main", { name: "Fix the HUD resize" }).getByText("Question cancelled.", { exact: true })).toHaveCount(0);
});
