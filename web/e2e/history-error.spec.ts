// A chat whose history could not be read says so with Retry, never that it has no messages; Retry reads it.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

test("a chat whose history failed to load offers Retry, which brings its messages", async ({ page }) => {
  await open(page, "#/topic/t10");
  const chat = page.getByRole("main", { name: "Watering plan" });
  const failed = chat.getByText("Couldn't load this chat's history");
  const retry = chat.getByRole("button", { name: "Retry" });
  await expect(failed).toBeVisible();
  await expect(retry).toBeVisible();
  await expect(chat.getByText("No messages yet")).toHaveCount(0);
  // Read again, slowly enough to see it.
  await fetch(`${MOCK}/history?ms=1500`);
  await retry.click();
  await expect(chat.getByTestId("chat-history").getByText("Loading history")).toBeVisible();
  await expect(retry).toHaveCount(0);
  await expect(chat.getByText("Water the tomatoes and peppers at 6:00 each day, and the herbs every other day.")).toBeVisible({ timeout: 10_000 });
  await expect(chat.getByText("Plan the garden's watering for the heat this week.")).toBeVisible();
  await expect(chat.getByTestId("chat-history")).toHaveCount(0);
  await expect(chat.getByText("No messages yet")).toHaveCount(0);
});

test("a chat with some messages shows a failed history above them, and again when Retry fails", async ({ page }) => {
  await open(page, "#/topic/t8");
  const chat = page.getByRole("main", { name: "Health check" });
  const first = chat.getByText("Check the cluster and report anything unusual.");
  await expect(first).toBeVisible();
  await fetch(`${MOCK}/history?topic=t8&state=failed&ms=1500&fails`);
  const block = chat.getByTestId("chat-history");
  await expect(block.getByText("Couldn't load this chat's history")).toBeVisible();
  const above = async () => (await block.boundingBox())!.y < (await first.boundingBox())!.y;
  expect(await above()).toBe(true);
  await block.getByRole("button", { name: "Retry" }).click();
  await expect(block.getByText("Loading history")).toBeVisible();
  await expect(block.getByRole("button", { name: "Retry" })).toHaveCount(0);
  await expect(block.getByText("Couldn't load this chat's history")).toBeVisible({ timeout: 10_000 });
  await expect(block.getByRole("button", { name: "Retry" })).toBeVisible();
  await expect(first).toBeVisible();
});
