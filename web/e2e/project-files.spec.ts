// The web client against the mock endpoint: project files.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, agentsSent, projectRow } from "./helpers";

/** A project's muxscope.toml on its page, by its folder. */
const fileCard = (page: Page, folder: string) => page.getByRole("region", { name: `muxscope.toml in ${folder}` });

/** A declared agent's row in its file's card, by its id in the file. */
const declaredRow = (card: ReturnType<typeof fileCard>, id: string) => card.locator(`.declared-row[data-declared="${id}"]`);

test("shows a project's declared team with each agent's state, nested by its declared manager, and approves and starts them", async ({ page }) => {
  const approved = agentsSent(page, "approve_project_item");
  const started = agentsSent(page, "start_declared");
  await open(page, "#/project/billing");
  const card = fileCard(page, "~/billing");
  await expect(card.locator(".project-file__state")).toHaveText("Trusted");
  // The lead, then its team beneath it in the file's order, the one awaiting approval with no chat yet included.
  const rows = await card.locator(".declared-row").evaluateAll((rs) => rs.map((r) => `${(r as HTMLElement).dataset.depth ?? 0}${(r as HTMLElement).dataset.declared}`));
  expect(rows).toEqual(["0lead", "1backend", "1tests", "1docs"]);
  await expect(declaredRow(card, "lead")).toContainText("Running");
  await expect(declaredRow(card, "backend")).toContainText("Paused");
  await expect(declaredRow(card, "tests")).toContainText("Failed: kept exiting soon after starting");
  // Failure alone takes colour.
  await expect(declaredRow(card, "tests").locator(".row__subtitle")).toHaveClass(/is-alarm/);
  await expect(declaredRow(card, "backend").locator(".row__subtitle")).not.toHaveClass(/is-alarm/);
  // A running one opens its chat; Start where paused or failed; Approve where it waits.
  await expect(declaredRow(card, "lead").locator('a[href="#/topic/t16"]')).toBeVisible();
  await expect(declaredRow(card, "lead").getByRole("button")).toHaveCount(0);
  await expect(declaredRow(card, "tests").getByRole("button", { name: "Start" })).toBeVisible();
  // Approving says exactly what it starts, and sends the hash shown.
  await declaredRow(card, "docs").getByRole("button", { name: "Approve" }).click();
  const confirm = page.getByRole("dialog", { name: "Approve docs?" });
  await expect(confirm.locator("li")).toHaveText(["Agent API docs (docs): omp, low effort, in Billing lead’s team"]);
  await confirm.getByRole("button", { name: "Approve" }).click();
  await expect(page.locator(".toast")).toContainText("Approved docs");
  expect(approved).toEqual([{ folder: "/home/demo/billing", kind: "agent", id: "docs", hash: "billing-1" }]);
  await expect(declaredRow(card, "docs")).toContainText("Running");
  await expect(declaredRow(card, "docs").getByRole("button")).toHaveCount(0);
  // A schedule the file added waits too.
  await card.locator(".project-file__pending", { hasText: "weekly-deps" }).getByRole("button", { name: "Approve" }).click();
  const schedule = page.getByRole("dialog", { name: "Approve weekly-deps?" });
  await expect(schedule.locator("li")).toHaveText(["Schedule weekly-deps: cron 0 9 * * 1 (Europe/Athens), the same Codex agent each run in /home/demo/billing/backend"]);
  await schedule.getByRole("button", { name: "Approve" }).click();
  await expect(card.locator(".project-file__pending")).toHaveCount(0);
  expect(approved.at(-1)).toEqual({ folder: "/home/demo/billing", kind: "schedule", id: "weekly-deps", hash: "billing-1" });
  // The paused member's chat is listed with the exited ones until Start runs it again.
  const main = page.getByRole("main", { name: "billing" });
  await expect(main.getByRole("region", { name: "Exited" }).locator(".row", { hasText: "Invoice API" }).locator(".declared-mark")).toContainText("paused");
  await declaredRow(card, "backend").getByRole("button", { name: "Start" }).click();
  await expect(page.locator(".toast")).toContainText("Starting Invoice API");
  expect(started).toEqual([{ folder: "/home/demo/billing", id: "backend" }]);
  await expect(main.getByRole("region", { name: "Agents" }).locator(".row", { hasText: "Invoice API" })).toBeVisible();
  await expect(declaredRow(card, "backend")).toContainText("Running");
});

test("trusts a project's file with the hash it showed, and rereads it when the file changed since", async ({ page }) => {
  const trusts = agentsSent(page, "trust_project");
  await open(page, "#/project/peak-coach");
  const card = fileCard(page, "~/peak-coach");
  await expect(card.locator(".project-file__state")).toHaveText("Waiting for trust");
  await expect(card).toContainText("Nothing in it runs until you trust this folder.");
  // Its agents show nested by their declared manager before it is trusted.
  await expect(declaredRow(card, "meals")).toHaveAttribute("data-depth", "1");
  await expect(declaredRow(card, "coach")).toContainText("Untrusted");
  // The file changes after the page showed it.
  await fetch(`${MOCK}/project-file?folder=/home/demo/peak-coach&hash=coach-2`);
  await card.getByRole("button", { name: "Trust", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Trust ~/peak-coach?" });
  // Exactly what trusting starts: each agent and schedule, as the file the page showed declares them.
  await expect(dialog.locator("li")).toHaveText([
    "Agent Coach (coach): Claude Code, opus, medium effort, manages a team",
    "Agent Meal planner (meals): Codex, in Coach’s team",
    "Schedule morning-plan: cron 30 7 * * * (Europe/Athens), prompts coach",
  ]);
  await dialog.getByRole("button", { name: "Trust folder" }).click();
  await expect(page.locator(".toast")).toContainText("The file changed since it was shown. Look at it again.");
  await expect(card.locator(".project-file__state")).toHaveText("Waiting for trust");
  // Reread, so a second press carries the file as it is now.
  await expect.poll(() => trusts.length).toBe(1);
  await card.getByRole("button", { name: "Trust", exact: true }).click();
  await page.getByRole("dialog", { name: "Trust ~/peak-coach?" }).getByRole("button", { name: "Trust folder" }).click();
  await expect(card.locator(".project-file__state")).toHaveText("Trusted");
  expect(trusts.map((t) => t.hash)).toEqual(["coach-1", "coach-2"]);
  expect(trusts[1]).toEqual({ folder: "/home/demo/peak-coach", trusted: true, hash: "coach-2" });
  await expect(declaredRow(card, "coach")).toContainText("Running");
  // Untrusting asks first, and says what stays.
  await card.getByRole("button", { name: "Untrust", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Stop trusting ~/peak-coach?" })).toContainText("its agents keep running as ordinary agents");
});

test("says which projects' files need the owner, in the projects view and the overview, and shows why a file is invalid", async ({ page }) => {
  await open(page);
  await page.getByRole("radiogroup", { name: "Layout" }).getByRole("radio", { name: "Projects" }).click();
  await expect(projectRow(page, "peak-coach").locator(".file-need")).toHaveText("trust?");
  await expect(projectRow(page, "billing").locator(".file-need")).toHaveText("approve?");
  await expect(projectRow(page, "recipes").locator(".file-need")).toHaveText("toml invalid");
  await expect(projectRow(page, "recipes").locator(".file-need")).toHaveClass(/is-alarm/);
  await expect(projectRow(page, "muxscope").locator(".file-need")).toHaveCount(0);
  await open(page, "#/project/recipes");
  const card = fileCard(page, "~/recipes");
  await expect(card.locator(".project-file__state")).toHaveText("Invalid");
  await expect(card.locator(".project-file__error")).toHaveText("agents.cook: unknown key `nmae`");
  await expect(card).toContainText("Nothing changed from it");
  await open(page, "#/overview");
  const files = page.getByRole("region", { name: "Project files" });
  // shop's and peak-coach's wait for trust, api's and billing's have items to approve, garden's and recipes' do not check.
  await expect(files.locator(".overview__item")).toHaveCount(6);
  await expect(files.locator(".overview__item", { hasText: "api" })).toContainText("2 added to muxscope.toml wait for your approval");
  await expect(files.locator(".overview__item", { hasText: "peak-coach" })).toContainText("waits for you to trust its folder");
  await expect(files.locator(".overview__item", { hasText: "billing" })).toContainText("2 added to muxscope.toml wait for your approval");
  await files.locator(".overview__item", { hasText: "recipes" }).click();
  await expect(page.getByRole("main", { name: "recipes" })).toBeVisible();
});

test("a declared agent's menu offers no rename or leaving its team, pauses instead of stopping, and starts it again", async ({ page }) => {
  const started = agentsSent(page, "start_declared");
  // Its exited members are listed on its project's page.
  await open(page, "#/project/billing");
  const main = page.getByRole("main", { name: "billing" });
  const lead = main.locator(".row:not(.declared-row)").filter({ has: page.locator(".row__title", { hasText: /^Billing lead$/ }) });
  await expect(lead.locator(".declared-mark")).toHaveText("declared");
  await lead.getByRole("button", { name: "Actions for Billing lead" }).click();
  await expect(page.getByRole("menuitem", { name: "Pause agent" })).toBeVisible();
  for (const name of ["Rename", "Stop agent", "Stop Managing", "Start agent"]) await expect(page.getByRole("menuitem", { name })).toHaveCount(0);
  await page.keyboard.press("Escape");
  const failed = main.getByRole("region", { name: "Exited" }).locator(".row:not(.declared-row)", { hasText: "Ledger tests" });
  await expect(failed.locator(".declared-mark")).toContainText("failed");
  await failed.getByRole("button", { name: "Actions for Ledger tests" }).click();
  await expect(page.getByRole("menuitem", { name: "Start agent" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Remove from Manager" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // Pausing says what a stop does to a declared agent.
  await lead.getByRole("button", { name: "Actions for Billing lead" }).click();
  await page.getByRole("menuitem", { name: "Pause agent" }).click();
  const dialog = page.getByRole("dialog", { name: "Pause Billing lead?" });
  await expect(dialog).toContainText("it stays stopped until you start it again");
  await dialog.getByRole("button", { name: "Pause agent" }).click();
  await expect(lead.locator(".declared-mark")).toContainText("paused");
  // Its chat offers Start in its header.
  await lead.locator(".row__link").first().click();
  const head = page.locator(".chat__head");
  await expect(head.locator(".declared-mark")).toContainText("paused");
  await head.getByRole("button", { name: "Start" }).click();
  await expect(page.locator(".toast")).toContainText("Starting Billing lead");
  expect(started).toEqual([{ folder: "/home/demo/billing", id: "lead" }]);
  await expect(head.locator(".declared-mark")).toHaveText("declared");
  await expect(head.getByRole("button", { name: "Start" })).toHaveCount(0);
});

test("a schedule from a project's file is marked and read-only: pause and run now, never edit or delete", async ({ page }) => {
  await open(page, "#/schedules/billing");
  const listed = page.locator(".schedule-row", { hasText: "nightly-review" });
  await expect(listed.locator(".declared-mark")).toHaveText("muxscope.toml");
  await listed.click();
  const detail = page.locator(".schedule-detail");
  await expect(detail.locator("h2")).toHaveText("nightly-review");
  await expect(detail).toContainText("Declared in ~/billing/muxscope.toml");
  await expect(detail).toContainText("Declared agent lead, while it runs");
  await expect(detail.getByRole("button", { name: "Edit" })).toHaveCount(0);
  await expect(detail.getByRole("button", { name: "Delete" })).toHaveCount(0);
  await detail.getByRole("switch", { name: "Enabled" }).click();
  await expect(page.locator(".toast")).toContainText("Disabled");
  await detail.getByRole("button", { name: "Run now" }).click();
  await expect(page.getByRole("dialog", { name: "Run nightly-review now?" })).toContainText("only while that agent runs");
});

test("offers Trust only for an untrusted folder whose file checks, and Untrust only for a trusted folder", async ({ page }) => {
  // Untrusted and not checking: its error, what to do, and neither action.
  await open(page, "#/project/garden");
  const garden = fileCard(page, "~/garden");
  await expect(garden.locator(".project-file__state")).toHaveText("Untrusted, invalid");
  await expect(garden.locator(".project-file__state")).toHaveClass(/is-alarm/);
  await expect(garden.locator(".project-file__error")).toHaveText("schedules.water: cron needs five fields");
  await expect(garden).toContainText("Fix the file first: only then can you trust this folder.");
  await expect(garden.getByRole("button", { name: "Trust", exact: true })).toHaveCount(0);
  await expect(garden.getByRole("button", { name: "Untrust", exact: true })).toHaveCount(0);
  // Trusted and not checking: Untrust only.
  await open(page, "#/project/recipes");
  const recipes = fileCard(page, "~/recipes");
  await expect(recipes.getByRole("button", { name: "Untrust", exact: true })).toBeVisible();
  await expect(recipes.getByRole("button", { name: "Trust", exact: true })).toHaveCount(0);
  // Untrusted and checking: Trust only.
  await open(page, "#/project/peak-coach");
  const coach = fileCard(page, "~/peak-coach");
  await expect(coach.getByRole("button", { name: "Trust", exact: true })).toBeVisible();
  await expect(coach.getByRole("button", { name: "Untrust", exact: true })).toHaveCount(0);
  // A file that does not check reads as one to fix, trusted or not.
  await open(page);
  await page.getByRole("radiogroup", { name: "Layout" }).getByRole("radio", { name: "Projects" }).click();
  await expect(projectRow(page, "garden").locator(".file-need")).toHaveText("toml invalid");
  await expect(projectRow(page, "peak-coach").locator(".file-need")).toHaveText("trust?");
});

test("marks a project whose muxscope.toml needs the owner beside its name in the tree, the projects view, and on a phone", async ({ page }) => {
  await open(page);
  // The tree's project headers, without opening the project.
  const header = (name: string) => page.locator(".sidebar .project").filter({ has: page.locator(".project__name", { hasText: new RegExp(`^${name}$`) }) });
  await expect(header("peak-coach").locator(".file-need")).toHaveText("trust?");
  await expect(header("billing").locator(".file-need")).toHaveText("approve?");
  await expect(header("muxscope").locator(".file-need")).toHaveCount(0);
  await page.getByRole("radiogroup", { name: "Layout" }).getByRole("radio", { name: "Projects" }).click();
  await expect(projectRow(page, "shop").locator(".file-need")).toHaveText("trust?");
  await expect(projectRow(page, "recipes").locator(".file-need")).toHaveClass(/is-alarm/);
  await expect(projectRow(page, "shop").locator(".row__link")).toHaveAttribute("aria-label", /waits for you to trust the folder/);
  // A phone's list shows it too, and keeps the projects' order.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(projectRow(page, "shop").locator(".file-need")).toBeVisible();
  await expect(projectRow(page, "api").locator(".file-need")).toHaveText("approve?");
  await expect(page.locator(".sidebar .project-row .row__title")).toHaveText(["muxscope", "peak-coach", "groceries", "acme-art.shop", "garden", "docs-site", "billing", "recipes", "shop", "api"]);
});

test("folds a project's muxscope.toml to one line, remembered for its folder, open by default only while it needs the owner", async ({ page }) => {
  await open(page, "#/project/shop");
  const card = fileCard(page, "~/shop");
  const fold = card.locator(".project-file__fold");
  // Waiting for trust: open.
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  await expect(declaredRow(card, "lead")).toBeVisible();
  await fold.click();
  // One line: the file, its state, and nothing else.
  await expect(fold).toHaveAttribute("aria-expanded", "false");
  await expect(card.locator(".declared-row")).toHaveCount(0);
  await expect(card.locator(".project-file__folder")).toHaveCount(0);
  await expect(card.getByRole("button", { name: "Trust", exact: true })).toHaveCount(0);
  await expect(card.locator(".project-file__about")).toHaveText("muxscope.tomlWaiting for trust");
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(fold).toHaveAttribute("aria-expanded", "false");
  await expect(card.locator(".declared-row")).toHaveCount(0);
  // Another folder keeps its own.
  await open(page, "#/project/billing", { foldedFiles: JSON.stringify({ "/home/demo/shop": true }) });
  await expect(fileCard(page, "~/billing").locator(".project-file__fold")).toHaveAttribute("aria-expanded", "true");
  await expect(fileCard(page, "~/billing").locator(".project-file__about")).toContainText("Trusted· 2 awaiting approval");
  await open(page, "#/project/shop", { foldedFiles: JSON.stringify({ "/home/demo/shop": true }) });
  await fold.click();
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  await expect(declaredRow(card, "lead")).toBeVisible();
  // A trusted file with nothing to approve folds by default, but not while the owner approves on the page.
  await open(page, "#/project/api");
  const api = fileCard(page, "~/api");
  await declaredRow(api, "docs").getByRole("button", { name: "Approve" }).click();
  await page.getByRole("dialog", { name: "Approve docs?" }).getByRole("button", { name: "Approve" }).click();
  await api.locator(".project-file__pending", { hasText: "weekly-deps" }).getByRole("button", { name: "Approve" }).click();
  await page.getByRole("dialog", { name: "Approve weekly-deps?" }).getByRole("button", { name: "Approve" }).click();
  await expect(api.locator(".project-file__pending")).toHaveCount(0);
  await expect(api.locator(".project-file__fold")).toHaveAttribute("aria-expanded", "true");
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(api.locator(".project-file__fold")).toHaveAttribute("aria-expanded", "false");
  await expect(api.locator(".project-file__about")).toHaveText("muxscope.tomlTrusted");
});

test("opens a project file's details from its header: state, agents, schedules in words, what awaits approval, and its actions", async ({ page }) => {
  await open(page, "#/project/billing");
  const card = fileCard(page, "~/billing");
  // The chevron folds; it opens nothing.
  await card.locator(".project-file__fold").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await card.locator(".project-file__about").click();
  const info = page.getByRole("dialog", { name: "muxscope.toml in ~/billing" });
  await expect(info.locator(".file-info__facts")).toContainText("/home/demo/billing");
  await expect(info.locator(".file-info__facts")).toContainText("Trusted · 2 awaiting approval");
  const agents = info.getByRole("region", { name: "Agents" });
  await expect(agents.locator("li")).toHaveCount(4);
  await expect(agents.locator('li[data-declared="lead"]')).toContainText("Claude Code · opus · high effort · manages a team");
  await expect(agents.locator('li[data-declared="tests"]')).toContainText("Failed: kept exiting soon after starting");
  await expect(agents.locator('li[data-declared="tests"]')).toContainText("in Billing lead’s team");
  const schedules = info.getByRole("region", { name: "Schedules" });
  await expect(schedules.locator('li[data-schedule="nightly-review"]')).toContainText("Daily at 03:00, Europe/Athens (0 3 * * *)");
  await expect(schedules.locator('li[data-schedule="nightly-review"]')).toContainText("Prompts declared agent lead, while it runs");
  await expect(schedules.locator('li[data-schedule="weekly-deps"]')).toContainText("Mondays at 09:00, Europe/Athens (0 9 * * 1)");
  await expect(schedules.locator('li[data-schedule="weekly-deps"]')).toContainText("Codex, the same conversation each run");
  await expect(schedules.locator('li[data-schedule="weekly-deps"]')).toContainText("/home/demo/billing/backend");
  await expect(info).toContainText("The file is edited in the repository, not here.");
  await expect(info.getByRole("button", { name: "Untrust", exact: true })).toBeVisible();
  // Approving from it asks as the section does.
  await info.getByRole("region", { name: "Awaiting approval" }).locator("li", { hasText: "API docs" }).getByRole("button", { name: "Approve" }).click();
  await expect(page.getByRole("dialog", { name: "Approve docs?" }).locator("li")).toHaveText(["Agent API docs (docs): omp, low effort, in Billing lead’s team"]);
  await page.keyboard.press("Escape");
  // A cron without a timezone runs in UTC, and says so; a file that does not check shows its error in full.
  await open(page, "#/project/api");
  await fileCard(page, "~/api").locator(".project-file__about").click();
  await expect(page.getByRole("dialog", { name: "muxscope.toml in ~/api" }).locator('li[data-schedule="weekly-deps"]')).toContainText("Mondays at 09:00, UTC (no timezone given) (0 9 * * 1)");
  await open(page, "#/project/garden");
  await fileCard(page, "~/garden").locator(".project-file__about").click();
  const garden = page.getByRole("dialog", { name: "muxscope.toml in ~/garden" });
  await expect(garden.getByRole("region", { name: "Error" })).toContainText("schedules.water: cron needs five fields");
  await expect(garden).toContainText("Fix the file first");
  await expect(garden.getByRole("button", { name: "Trust", exact: true })).toHaveCount(0);
  // Trust from it confirms with what trusting starts.
  await open(page, "#/project/peak-coach");
  await fileCard(page, "~/peak-coach").locator(".project-file__about").click();
  await page.getByRole("dialog", { name: "muxscope.toml in ~/peak-coach" }).getByRole("button", { name: "Trust", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Trust ~/peak-coach?" })).toBeVisible();
});
