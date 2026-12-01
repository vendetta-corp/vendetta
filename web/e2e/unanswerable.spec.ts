// A press on a card that can no longer be answered fails saying why, and the card says it in place
// of its buttons: an approval whose agent restarted, a question whose agent exited (a message answers
// it now). The mock refuses every press so with `/unanswerable?reason=`. UNANSWERABLE_SHOTS names a
// folder for pictures.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const SHOTS = process.env.UNANSWERABLE_SHOTS;

test("an approval whose agent restarted fails saying so, and its card says it", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t3");
  // After `open`, which resets the mock.
  await fetch(`${MOCK}/unanswerable?reason=restarted`);
  const chat = page.locator(".chat__column");
  await chat.getByTestId("approval-card").getByRole("button", { name: "Allow once" }).click();
  await expect(page.locator(".toast")).toHaveText("The agent restarted, so this can no longer be answered. Nothing was sent.");
  // Nothing was sent: the toast warns, never a success's tick.
  await expect(page.locator(".toast")).toHaveClass(/toast--warning/);
  await expect(chat.getByTestId("approval-card")).toHaveCount(0);
  const ended = chat.getByTestId("approval-settled").last();
  await expect(ended.locator(".approval-card__line")).toHaveText("ClosedBash · Push the release notes");
  await expect(ended.getByTestId("answerable-note")).toHaveText("No longer answerable: the agent restarted.");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-approval.png` });
});

test("a question whose agent exited fails saying a message answers it, and its card says so", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t2");
  // After `open`, which resets the mock.
  await fetch(`${MOCK}/unanswerable?reason=exited`);
  const card = page.locator(".question");
  await card.getByRole("radio", { name: /Top right/ }).click();
  await expect(page.locator(".toast")).toHaveText(
    "The agent exited, so this can no longer be answered here. Send a message to continue its conversation. Nothing was sent.",
  );
  await expect(page.locator(".toast")).toHaveClass(/toast--warning/);
  await expect(card).toHaveCount(0);
  const ended = page.locator(".asked");
  await expect(ended.getByTestId("answerable-note")).toHaveText("The agent exited. Send a message to continue its conversation.");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-question.png` });
});
