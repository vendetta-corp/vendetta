// Schedules made and run through their dialogs, against the mock endpoint. Tasks, the calendar, and project schedules: src/ui/tasks-schedules.test.tsx.
import { expect } from "@playwright/test";
import { open, sentFrames, test } from "./helpers";

test("manages schedules: acknowledge, run, create, and open a run's chat", async ({ page }) => {
  await open(page, "#/schedules");
  await expect(page.locator(".worker")).toContainText("Scheduler running");
  await page.locator(".schedule-row", { hasText: "tesla-news" }).click();
  await expect(page.locator(".notice--warning")).toContainText("Paused for your check");
  await page.getByRole("button", { name: "I checked. Acknowledge" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Acknowledge and enable" }).click();
  await expect(page.locator(".toast")).toHaveText("Acknowledged");
  await page.getByRole("button", { name: "Run now" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Run now" }).click();
  await expect(page.locator(".toast")).toHaveText("Prompt sent", { timeout: 8000 });
  await page.locator(".run--linked").first().click();
  await expect(page.locator(".chat__title")).toContainText("Checkout copy");
  await page.goto("/#/schedules");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByPlaceholder("daily-health-check").fill("morning-review");
  await dialog.getByLabel("Folder").fill("/home/me/projects/vendetta");
  await dialog.getByPlaceholder("What the agent should do").fill("Review overnight changes.");
  await expect(dialog.locator(".field__help", { hasText: "Next run" })).toBeVisible();
  await dialog.getByRole("button", { name: "Add" }).click();
  await expect(page.locator(".schedule-row", { hasText: "morning-review" })).toBeVisible();
});

test("a schedule goes to the same agent each time or runs only on demand, and opens the agent it remembers", async ({ page }) => {
  const frames = sentFrames(page, ["schedule"]);
  await open(page, "#/schedules");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByPlaceholder("daily-health-check").fill("standup");
  // On demand has no time of its own, so nothing is previewed.
  await dialog.getByRole("radio", { name: "On demand" }).click();
  await expect(dialog.getByText("Runs only when you press Run now, or a webhook calls it.")).toBeVisible();
  await expect(dialog.getByLabel("Time zone")).toHaveCount(0);
  // Only providers whose conversations can be prompted again and resumed.
  await dialog.getByRole("radio", { name: "Same agent each time" }).click();
  await expect(dialog.getByLabel("Provider").locator("option")).toHaveText(["Default provider", "Codex", "OMP", "Claude"]);
  await dialog.getByLabel("Provider").selectOption("codex");
  await expect(dialog.getByText("later runs prompt that same one, resuming it if it exited")).toBeVisible();
  await dialog.getByLabel("Folder").fill("/home/me/projects/vendetta");
  await dialog.getByPlaceholder("What the agent should do").fill("Summarize what changed since your last summary.");
  await dialog.getByRole("button", { name: "Add" }).click();
  const row = page.locator(".schedule-row", { hasText: "standup" });
  await expect(row).toContainText("On demand");
  const sent = frames.find((f) => f.action === "create")?.args as Record<string, unknown>;
  expect(sent).toMatchObject({ id: "standup", on_demand: true, reuse: true, provider: "codex" });
  expect(Object.keys(sent).filter((k) => ["cron", "at", "timezone", "new", "session_id"].includes(k))).toEqual([]);
  expect(frames.filter((f) => f.action === "preview" && (f.args as Record<string, unknown>).on_demand)).toEqual([]);
  // Its details say whom it prompts; the first run starts the agent, which then opens from here.
  await row.click();
  const detail = page.locator(".schedule-detail");
  const agent = detail.locator(".panel", { hasText: "Conversation" });
  await expect(agent).toContainText("Same agent each time");
  await expect(agent).toContainText("The first run starts it");
  await detail.getByRole("button", { name: "Run now" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Run now" }).click();
  await expect(page.locator(".toast")).toHaveText("Prompt sent", { timeout: 8000 });
  // A webhook's run and one that replaced a deleted agent say so.
  await expect(detail.locator(".runs")).toContainText("Run by webhook deploy");
  await expect(detail.locator(".runs")).toContainText("Started a new agent: the last one was deleted");
  await detail.getByRole("link", { name: "Product photos" }).click();
  await expect(page.getByRole("main", { name: "Product photos" })).toBeVisible();
  // The editor shows both choices again, and switching to a new agent each time sends that.
  await page.goto("/#/schedule/standup");
  await page.locator(".schedule-detail").getByRole("button", { name: "Edit" }).click();
  await expect(dialog.getByRole("radio", { name: "On demand" })).toHaveAttribute("aria-checked", "true");
  await expect(dialog.getByRole("radio", { name: "Same agent each time" })).toHaveAttribute("aria-checked", "true");
  await dialog.getByRole("radio", { name: "New each time" }).click();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.locator(".toast")).toHaveText("Saved");
  expect(frames.find((f) => f.action === "update")?.args).toMatchObject({ on_demand: true, new: true, provider: "codex" });
  await expect(page.locator(".schedule-detail .panel", { hasText: "Conversation" })).toContainText("New each time");
});
