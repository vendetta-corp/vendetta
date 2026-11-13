// The web client against the mock endpoint: personal tasks, the calendar, and schedules.
import { expect, test } from "@playwright/test";
import { open, sentFrames } from "./helpers";

test("completes, edits, snoozes, and creates personal tasks", async ({ page }) => {
  await open(page, "#/tasks");
  await page.getByRole("button", { name: "Mark Read the Bun 2 changelog done" }).click();
  await expect(page.locator(".task-section", { hasText: "done" })).toContainText("Read the Bun 2 changelog");
  await page.getByRole("button", { name: "Reopen" }).click();
  await expect(page.locator(".task-section", { hasText: "Personal" })).toContainText("Read the Bun 2 changelog");
  await page.getByRole("button", { name: "Actions for Coach check-in" }).click();
  await page.getByRole("menuitem", { name: "Snooze" }).click();
  await page.getByRole("menuitem", { name: "Tomorrow morning" }).click();
  await expect(page.locator(".task-section", { hasText: "snoozed" })).toContainText("Coach check-in");
  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Title").fill("Buy coffee");
  await dialog.getByRole("switch", { name: "Deadline" }).click();
  await dialog.getByRole("button", { name: "Add" }).click();
  await expect(page.locator(".toast")).toHaveText("Task added");
  await expect(page.locator(".task", { hasText: "Buy coffee" })).toContainText("Due");
});

test("shows tasks on a week calendar and opens them", async ({ page }) => {
  await open(page, "#/tasks", { tasksCalendar: "true" });
  await expect(page.locator(".calendar__head")).toHaveCount(7);
  await expect(page.locator(".late-label")).toHaveText("1 overdue");
  // The task is two to three hours ahead: late on a Sunday, that is next week.
  const entry = page.locator(".entry", { hasText: "Coach check-in" });
  await expect(page.locator(".entry").first()).toBeVisible();
  if (!(await entry.count())) await page.getByRole("button", { name: "Next week" }).click();
  await entry.click();
  await expect(page.getByRole("dialog", { name: "edit task" }).or(page.locator("dialog", { hasText: "edit task" }))).toBeVisible();
});

test("opens the calendar from the home list", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Calendar" }).click();
  await expect(page.locator(".calendar")).toBeVisible();
});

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
  await dialog.getByLabel("Folder").fill("/home/me/projects/muxscope");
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
  await expect(dialog.getByLabel("Provider").locator("option")).toHaveText(["Default provider", "claude", "codex", "omp"]);
  await dialog.getByLabel("Provider").selectOption("codex");
  await expect(dialog.getByText("later runs prompt that same one, resuming it if it exited")).toBeVisible();
  await dialog.getByLabel("Folder").fill("/home/me/projects/muxscope");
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

test("opens a project's schedules from its header", async ({ page }) => {
  await open(page);
  const button = page.getByRole("link", { name: "muxscope schedules, 2" });
  await expect(button).toBeVisible();
  // muxscope's, and billing's file schedule.
  await expect(page.locator('.project__link[href^="#/schedules"]')).toHaveCount(2);
  await button.click();
  await expect(page).toHaveURL(/#\/schedules\/muxscope$/);
  await expect(page.locator(".screen__head h1")).toHaveText("muxscope");
  await expect(page.locator(".schedule-row")).toHaveCount(2);
  await expect(page.locator(".schedule-row", { hasText: "tesla-news" })).toHaveCount(0);
  await page.locator(".schedule-row", { hasText: "daily-health-check" }).click();
  await expect(page).toHaveURL(/#\/schedules\/muxscope\/daily-health-check$/);
  await expect(page.locator(".schedule-row")).toHaveCount(2);
  await page.getByRole("button", { name: "All schedules" }).click();
  // billing's file schedule among them.
  await expect(page.locator(".schedule-row")).toHaveCount(4);
});

test("files tasks under projects and opens a project's tasks", async ({ page }) => {
  await open(page);
  await page.getByRole("link", { name: "muxscope tasks, 1" }).click();
  await expect(page).toHaveURL(/#\/tasks\/muxscope$/);
  await expect(page.locator(".screen__head h1")).toHaveText("muxscope");
  await expect(page.locator(".task")).toHaveCount(1);
  await expect(page.locator(".task")).toContainText("Review the iOS build");
  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Project")).toHaveValue("muxscope");
  await dialog.getByLabel("Title").fill("Ship the web client");
  await dialog.getByRole("button", { name: "Add" }).click();
  await expect(page.locator(".task", { hasText: "Ship the web client" })).toBeVisible();
  await page.getByRole("button", { name: "All tasks" }).click();
  await expect(page.locator(".task-section__project")).toHaveText(["Personal", "acme-art.shop", "muxscope"]);
  await page.locator(".task", { hasText: "Read the Bun 2 changelog" }).locator(".task__body").click();
  await page.getByRole("dialog").getByLabel("Project").selectOption("muxscope");
  await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(page.locator(".task-section", { hasText: "muxscope" })).toContainText("Read the Bun 2 changelog");
  await page.locator(".task-section__project a", { hasText: "acme-art.shop" }).click();
  await expect(page).toHaveURL(/#\/tasks\/acme-art\.shop$/);
  await page.locator(".project", { hasText: "acme-art.shop" }).click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Project tasks" })).toBeVisible();
});

test("opens tasks from the toolbar", async ({ page }) => {
  await open(page, "#/", { tasksCalendar: "true" });
  await page.getByRole("button", { name: "More" }).click();
  await expect(page.getByRole("menuitem", { name: "Tasks" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Tasks", exact: true }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
  await expect(page.locator(".tasks")).toBeVisible();
});
