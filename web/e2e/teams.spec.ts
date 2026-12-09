// The web client against the mock endpoint: managers and their teams.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, row, selectionBar, projectGroup, titled, launched, online, test, recordId } from "./helpers";

/** Opens the search from the chat list's box and types into it. */
async function searchFor(page: Page, text: string) {
  await page.getByLabel("Search chats").click();
  await page.getByRole("dialog", { name: "Search" }).getByRole("combobox").fill(text);
}

/** A chat the search found, by its exact title. */
const found = (page: Page, title: string) => page.getByRole("dialog", { name: "Search" }).getByRole("option").filter({ has: page.locator(".switcher__title", { hasText: new RegExp(`^${title}$`) }) });

test("nests a manager's team beneath it, marks the manager, and never the Master", async ({ page }) => {
  await open(page);
  const manager = row(page, "Fix the HUD resize");
  await expect(manager.locator(".team-tag--manager")).toBeVisible();
  await expect(manager).not.toHaveClass(/row--member/);
  await expect(row(page, "Release notes")).not.toHaveClass(/row--member/);
  await expect(manager.locator(".team-tag--manager")).toHaveText("Manager");
  await expect(manager.locator(".team-tag--manager")).toHaveAttribute("title", "Manager of 2 agents");
  await expect(row(page, "Master").locator(".team-tag")).toHaveCount(0);
  // Its members come right beneath it, one level in.
  const listed = await projectGroup(page, "vendetta")
    .locator(".row")
    .evaluateAll((rows) => rows.map((r) => ({ title: r.querySelector(".row__title")?.textContent, member: r.classList.contains("row--member"), x: r.getBoundingClientRect().x })));
  const at = listed.findIndex((r) => r.title === "Fix the HUD resize");
  expect(listed.slice(at + 1, at + 3).map((r) => r.title).sort()).toEqual(["Resumed audit", "Web client parity"]);
  expect(listed.slice(at + 1, at + 3).every((r) => r.member && r.x > listed[at].x)).toBe(true);
  // The project's own page nests them the same way.
  await page.locator(".project__toggle", { hasText: "vendetta" }).click();
  const agents = page.getByRole("main", { name: "vendetta" }).getByRole("region", { name: "Agents" });
  await expect(agents.locator(".row--member")).toHaveCount(2);
  await expect(agents.locator(".row", { hasText: "Fix the HUD resize" }).locator(".team-tag--manager")).toBeVisible();
});

test("New agent in team starts one in the manager's project and team, beneath it from its first frame", async ({ page }) => {
  await open(page);
  await row(page, "Fix the HUD resize").click();
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "New agent in team…" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await expect(screen.getByTestId("new-chat-in-team")).toHaveText("Joins Fix the HUD resize’s team");
  // Sent to its manager's team, never to the Master.
  await expect(screen.getByRole("button", { name: "To Master" })).toHaveCount(0);
  await screen.getByRole("textbox", { name: "First message" }).fill("Check the HUD on a second monitor");
  await screen.getByRole("button", { name: "Start in vendetta" }).click();
  await expect.poll(async () => (await launched()).at(-1)).toMatchObject({ in_team: "t2", prompt: "Check the HUD on a second monitor" });
  // Beneath its manager, muted, never at the top level first.
  const created = projectGroup(page, "vendetta").locator(".row", { has: page.locator(".row__title", { hasText: /^New / }) });
  await expect(created).toHaveCount(1);
  await expect(created).toHaveClass(/row--member/);
});

test("tags managers wherever their names show, and members wherever they are not beneath their manager", async ({ page }) => {
  await open(page);
  const lead = row(page, "Docs lead");
  await expect(lead.locator(".team-tag--manager")).toHaveText("Manager");
  // Beneath its manager, from another project, a member wears no member tag, only its own project.
  const sweep = titled(projectGroup(page, "docs-site"), "Changelog sweep");
  await expect(sweep).toHaveClass(/row--member/);
  await expect(sweep.locator(".team-tag--member")).toHaveCount(0);
  await expect(sweep.locator(".elsewhere-tag")).toHaveText("acme-art.shop");
  await expect(page.locator(".sidebar .row--member .team-tag--member")).toHaveCount(0);
  // In its own project it heads its own row, managed by its manager elsewhere.
  await expect(titled(projectGroup(page, "acme-art.shop"), "Changelog sweep").locator(".managed-by")).toHaveText("Managed by Docs lead");
  // The search lists it once, with its manager's name.
  await searchFor(page, "sweep");
  const alone = found(page, "Changelog sweep");
  await expect(alone).toHaveCount(1);
  const tag = alone.locator(".team-tag--member");
  await expect(tag).toContainText("Docs lead");
  await expect(tag).toBeVisible();
  await page.keyboard.press("Escape");
  // History lists every agent away from its manager.
  await page.getByRole("radio", { name: "History" }).click();
  const history = (title: string) => page.locator(".sidebar .row--history").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });
  await expect(history("Fix the HUD resize").locator(".team-tag--manager")).toHaveText("Manager");
  // A member's manager goes on the metadata line, so its own name keeps the first.
  await expect(history("Web client parity").locator(".row__subtitle .team-tag--member")).toContainText("Fix the HUD resize");
  await expect(history("Web client parity").locator(".row__top .team-tag")).toHaveCount(0);
  await expect(history("Web client parity").locator(".row__subtitle")).toHaveText("vendettaFix the HUD resizeManaged by Fix the HUD resize");
  // Its provider is an icon, named for assistive technology.
  await expect(history("Web client parity").locator(".row__subtitle").getByRole("img", { name: "Claude" })).toBeVisible();
  // Its harness's own logo, not the generic icon.
  await expect(history("Web client parity").locator(".row__subtitle [data-provider=claude] img")).toHaveCount(1);
  await expect(history("Changelog sweep").locator(".row__subtitle .team-tag--member")).toContainText("Docs lead");
  // A manager's tag leads its second line, so the name keeps the first.
  await expect(history("Fix the HUD resize").locator(".row__subtitle .team-tag--manager")).toHaveText("Manager");
  await expect(history("Fix the HUD resize").locator(".row__top .team-tag")).toHaveCount(0);
  // The whole first line shows the member's own name.
  const name = history("Resumed audit").locator(".row__title");
  expect(await name.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await expect(history("Release notes").locator(".team-tag")).toHaveCount(0);
  // A member's chat header names its manager, and opens its chat.
  await page.goto("/#/topic/t1");
  const member = page.getByRole("main", { name: "Web client parity" });
  const header = member.locator(".chat__head");
  await expect(header.getByRole("button", { name: "Managed by Fix the HUD resize" })).toBeVisible();
  await expect(header.locator(".team-tag--manager")).toHaveCount(0);
  await header.getByRole("button", { name: "Managed by Fix the HUD resize" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  await expect(page.getByRole("main", { name: "Fix the HUD resize" }).locator(".chat__head .team-tag--manager")).toHaveText("Manager");
  // The overview's cards say so too: how many a manager manages, and a member's first manager.
  await page.getByRole("button", { name: "Overview" }).click();
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.getByRole("group", { name: "Fix the HUD resize", exact: true }).locator(".dash-team")).toHaveText("Manages 2");
  await expect(overview.getByRole("group", { name: "Web client parity", exact: true }).locator(".dash-team")).toHaveText("↳ Fix the HUD resize");
  await expect(overview.getByRole("group", { name: "Checkout copy", exact: true }).locator(".dash-team")).toHaveCount(0);
});

test("a manager's name keeps its row's first line at 1280 wide, its tag leading the second", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page);
  await fetch(`${MOCK}/retitle?topic=t2&title=${encodeURIComponent("Review team agents")}`);
  const manager = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Review team agents$/ }) });
  await expect(manager.locator(".row__bottom .team-tag--manager")).toHaveText("Manager");
  await expect(manager.locator(".row__top .team-tag")).toHaveCount(0);
  // The whole name shows beside only the time and its marks.
  expect(await manager.locator(".row__title").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  // The search shows a member's manager by name.
  await searchFor(page, "parity");
  await expect(found(page, "Web client parity").locator(".team-tag--member")).toContainText("Review team agents");
});

test("a chat header keeps the Manager tag beside a name that fits, and moves it beneath one that does not", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page, "#/topic/t2");
  const head = page.locator(".chat__head");
  await expect(head.locator(".chat__name .team-tag--manager")).toHaveText("Manager");
  await fetch(`${MOCK}/retitle?topic=t2&title=${encodeURIComponent("Review team agents and await requests from the owner, ".repeat(4).trim())}`);
  await expect(head.locator("p .team-tag--manager")).toHaveText("Manager");
  await expect(head.locator(".chat__name .team-tag")).toHaveCount(0);
  await fetch(`${MOCK}/retitle?topic=t2&title=Lead`);
  await expect(head.locator(".chat__name .team-tag--manager")).toHaveText("Manager");
});

test("a member's tag clips a long manager name, and none shows once its manager is gone", async ({ page }) => {
  await open(page, "#/topic/t12");
  const header = page.getByRole("main", { name: "Changelog sweep" }).locator(".chat__head");
  await expect(header.locator(".team-tag--member")).toContainText("Docs lead");
  await fetch(`${MOCK}/retitle?topic=t11&title=${encodeURIComponent("Review team agents and await requests")}`);
  await expect(header.locator(".team-tag--member")).toContainText("Review team agent…");
  await fetch(`${MOCK}/forget?topic=t11`);
  await expect(header.locator(".team-tag")).toHaveCount(0);
});

test("folds a manager's team beneath it, says what it hides, remembers it, and a search still finds its members", async ({ page }) => {
  await open(page);
  const manager = row(page, "Fix the HUD resize");
  const fold = manager.getByRole("button", { name: "Hide Fix the HUD resize’s team" });
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  // Only a manager with members beneath it folds.
  await expect(projectGroup(page, "vendetta").locator(".row__fold")).toHaveCount(1);
  await fold.click();
  const unfold = manager.getByRole("button", { name: "Show Fix the HUD resize’s team" });
  await expect(unfold).toHaveAttribute("aria-expanded", "false");
  await expect(projectGroup(page, "vendetta").locator(".row--member")).toHaveCount(0);
  await expect(row(page, "Web client parity")).toHaveCount(0);
  await expect(manager.locator(".row__folded")).toHaveText("2 hidden");
  await expect(manager.locator(".row__folded .state-dot")).toHaveCount(0);
  // A hidden member asking shows on its manager.
  await fetch(`${MOCK}/ask?topic=t1&question=release`);
  await expect(manager.locator(".row__folded").getByRole("img", { name: "Question waiting" })).toBeVisible();
  await expect(manager.locator(".row__folded")).toHaveAttribute("title", "2 members hidden, 1 needs you");
  // This device remembers it.
  await page.reload();
  await online(page);
  await expect(manager.locator(".row__folded")).toHaveText("2 hidden");
  await expect(row(page, "Web client parity")).toHaveCount(0);
  expect(await page.evaluate(() => localStorage.getItem("vendetta.foldedTeams"))).toBe(JSON.stringify(["t2"]));
  // The search finds hidden members anyway, and the list keeps them hidden.
  await searchFor(page, "parity");
  await expect(found(page, "Web client parity")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(row(page, "Web client parity")).toHaveCount(0);
  // Alt+Down steps over the hidden members.
  await row(page, "Fix the HUD resize").click();
  await expect(page.getByRole("main", { name: "Fix the HUD resize" })).toBeVisible();
  await page.keyboard.press("Alt+ArrowDown");
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  // From the keyboard.
  await unfold.focus();
  // Just after a navigation, a press can land before the focus does.
  await expect(unfold).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  await expect(projectGroup(page, "vendetta").locator(".row--member")).toHaveCount(2);
  await expect(manager.locator(".row__folded")).toHaveCount(0);
  await page.reload();
  await expect(projectGroup(page, "vendetta").locator(".row--member")).toHaveCount(2);
});

/** An agent in the Add to Manager dialog by its exact title, not by a member tag naming it. */
const choice = (page: Page, title: string) => page.getByRole("dialog", { name: "Add to Manager" }).locator(".project-option").filter({ has: page.locator(".project-option__title", { hasText: new RegExp(`^${title}$`) }) });

/** The rows of a project in the chat list: title, depth, and left edge. */
const listedRows = (page: Page, project: string) =>
  projectGroup(page, project)
    .locator(".row")
    .evaluateAll((rows) => rows.map((r) => ({ title: r.querySelector(".row__title")?.textContent ?? "", depth: Number((r as HTMLElement).dataset.depth ?? 0), x: Math.round(r.getBoundingClientRect().x) })));

test("nests a sub-manager's team beneath it, three levels deep, in the chat list and the project's page", async ({ page }) => {
  await open(page);
  const rows = await listedRows(page, "docs-site");
  const titles = rows.map((r) => `${"  ".repeat(r.depth)}${r.title}`);
  // Docs lead manages API reference lead and Changelog sweep; API reference lead manages two of its own.
  const lead = titles.indexOf("Docs lead");
  expect(titles.slice(lead, lead + 5)).toEqual(["Docs lead", "  API reference lead", "    Endpoint examples", "    Error codes table", "  Changelog sweep"]);
  const x = (title: string) => rows.find((r) => r.title === title)!.x;
  expect(x("API reference lead")).toBeGreaterThan(x("Docs lead"));
  expect(x("Endpoint examples")).toBeGreaterThan(x("API reference lead"));
  expect(x("Endpoint examples")).toBe(x("Error codes table"));
  expect(x("Changelog sweep")).toBe(x("API reference lead"));
  // The sub-manager wears Manager and folds; nested beneath its manager, no member tag.
  const sub = titled(projectGroup(page, "docs-site"), "API reference lead");
  await expect(sub.locator(".team-tag--manager")).toHaveAttribute("title", "Manager of 2 agents");
  await expect(sub.locator(".team-tag--member")).toHaveCount(0);
  await expect(sub.getByRole("button", { name: "Hide API reference lead’s team" })).toBeVisible();
  await expect(row(page, "Docs lead").locator(".team-tag--manager").first()).toHaveAttribute("title", "Manager of 2 agents");
  // The search tags a member with its direct manager.
  await searchFor(page, "error codes");
  await expect(found(page, "Error codes table").locator(".team-tag--member")).toContainText("API reference lead");
  // The sub-manager wears both tags.
  await page.getByRole("dialog", { name: "Search" }).getByRole("combobox").fill("API reference");
  const subFound = found(page, "API reference lead");
  await expect(subFound.locator(".team-tag--manager")).toHaveText("Manager");
  await expect(subFound.locator(".team-tag--member")).toContainText("Docs lead");
  await page.keyboard.press("Escape");
  // The project's own page nests them the same way, and its search keeps the chain above a match.
  await page.locator(".project__toggle", { hasText: "docs-site" }).click();
  const main = page.getByRole("main", { name: "docs-site" });
  const agents = main.getByRole("region", { name: "Agents" });
  await expect(agents.locator('.row[data-depth="2"]')).toHaveCount(2);
  await expect(agents.locator('.row[data-depth="1"]')).toHaveCount(2);
  await main.getByLabel("Search docs-site").fill("endpoint");
  await expect(agents.locator(".row .row__title")).toHaveText(["Docs lead", "API reference lead", "Endpoint examples"]);
});

test("folding a manager hides its whole subtree, folding a sub-manager only its own team", async ({ page }) => {
  await open(page);
  const docs = projectGroup(page, "docs-site");
  const sub = titled(docs, "API reference lead");
  await sub.getByRole("button", { name: "Hide API reference lead’s team" }).click();
  await expect(titled(docs, "Endpoint examples")).toHaveCount(0);
  await expect(titled(docs, "Error codes table")).toHaveCount(0);
  await expect(titled(docs, "Changelog sweep")).toHaveClass(/row--member/);
  await expect(sub.locator(".row__folded")).toHaveText("2 hidden");
  // The manager above hides everything beneath it, and counts it all.
  const lead = titled(docs, "Docs lead");
  await lead.getByRole("button", { name: "Hide Docs lead’s team" }).click();
  await expect(docs.locator(".row--member")).toHaveCount(0);
  await expect(lead.locator(".row__folded")).toHaveText("4 hidden");
  // Unfolded again, the sub-manager's own fold still holds.
  await lead.getByRole("button", { name: "Show Docs lead’s team" }).click();
  await expect(titled(docs, "API reference lead")).toHaveClass(/row--member/);
  await expect(titled(docs, "Endpoint examples")).toHaveCount(0);
  await titled(docs, "API reference lead").getByRole("button", { name: "Show API reference lead’s team" }).click();
  await expect(titled(docs, "Endpoint examples")).toHaveAttribute("data-depth", "2");
});

test("a sub-manager leaves its team keeping its own, and a manager never joins a team beneath it", async ({ page }) => {
  // Every row of a project shows, as the HUD manager's team joins docs-site.
  await open(page, "#/", { projectLimit: "0" });
  const docs = projectGroup(page, "docs-site");
  // A manager joins another's team: the HUD manager and its team go beneath Docs lead.
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Docs lead" }).click();
  await selectionBar(page).getByRole("button", { name: "Add to Manager…" }).click();
  const dialog = page.getByRole("dialog", { name: "Add to Manager" });
  const choices = dialog.locator(".project-option");
  await expect(choices.first()).toBeVisible();
  // Nothing in its own team, at any depth, can take it.
  for (const title of ["Docs lead", "API reference lead", "Endpoint examples", "Error codes table", "Changelog sweep", "Master"]) await expect(choice(page, title)).toHaveCount(0);
  await dialog.getByRole("button", { name: "Close" }).click();
  await page.getByRole("checkbox", { name: "Select Docs lead" }).click();
  await page.getByRole("checkbox", { name: "Select Fix the HUD resize" }).click();
  await selectionBar(page).getByRole("button", { name: "Add to Manager…" }).click();
  await choice(page, "Docs lead").click();
  await expect(page.locator(".toast")).toHaveText("Added 1 agent to Docs lead");
  await expect(titled(docs, "Fix the HUD resize")).toHaveAttribute("data-depth", "1");
  await expect(titled(docs, "Web client parity")).toHaveAttribute("data-depth", "2");
  // A sub-manager's menu offers leaving its team, never dissolving its own.
  await titled(docs, "API reference lead").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Stop Managing" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Remove from Docs lead’s Team" }).click();
  await expect(page.locator(".toast")).toHaveText("Removed from Docs lead's team");
  const sub = titled(docs, "API reference lead");
  await expect(sub).not.toHaveClass(/row--member/);
  await expect(sub.locator(".team-tag--manager")).toHaveText("Manager");
  await expect(titled(docs, "Endpoint examples")).toHaveAttribute("data-depth", "1");
});

test("selects agents and starts a manager for them with a request", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Select agents" }).click();
  const bar = selectionBar(page);
  await expect(bar).toBeVisible();
  // Never the Master, nor a project.
  await expect(page.getByRole("checkbox", { name: "Select Master" })).toHaveCount(0);
  await expect(page.locator(".sidebar .project").getByRole("checkbox")).toHaveCount(0);
  await page.getByRole("checkbox", { name: "Select Checkout copy" }).click();
  await page.getByRole("checkbox", { name: "Select Product photos" }).click({ modifiers: ["ControlOrMeta"] });
  await expect(page.getByRole("checkbox", { name: "Select Product photos" })).toHaveAttribute("aria-checked", "true");
  await expect(bar).toContainText("2 selected");
  // Neither is in a team.
  await expect(bar.getByRole("button", { name: "Remove from Manager" })).toHaveCount(0);
  await bar.getByRole("button", { name: "New Manager" }).click();
  const dialog = page.getByRole("dialog", { name: "New manager" });
  await expect(dialog.getByRole("radiogroup", { name: "Type" })).toHaveCount(0);
  await expect(dialog.getByRole("list", { name: "Team" }).getByRole("listitem")).toHaveText([/Checkout copy/, /Product photos/]);
  // It starts where the first of them runs.
  await expect(dialog.getByRole("option", { name: /acme-art\.shop/ })).toHaveAttribute("aria-selected", "true");
  await dialog.getByLabel("Request").fill("Ship the spring sale.\nKeep the copy short.");
  await dialog.getByRole("button", { name: "Start manager" }).click();
  await expect(dialog).toHaveCount(0);
  // Its chat opens at once, starting.
  await expect(page.getByRole("main", { name: "New manager" })).toBeVisible();
  await expect(bar).toHaveCount(0);
  const shop = projectGroup(page, "acme-art.shop");
  const manager = shop.locator(".row", { hasText: "New manager" });
  await expect(manager.locator(".team-tag--manager")).toBeVisible();
  await expect(titled(shop, "Checkout copy")).toHaveClass(/row--member/);
  await expect(titled(shop, "Product photos")).toHaveClass(/row--member/);
  // Its brief carries the request.
  await manager.click();
  await expect(page.getByRole("main", { name: "New manager" }).locator(".message--owner")).toContainText("Ship the spring sale.");
});

test("adds agents to a manager from another project, and warns when it was not told", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Checkout copy" }).click();
  await selectionBar(page).getByRole("button", { name: "Add to Manager…" }).click();
  const dialog = page.getByRole("dialog", { name: "Add to Manager" });
  const choices = dialog.locator(".project-option");
  // Managers first; never the Master or the chosen. A member of a team may manage one.
  await expect(choices.first()).toContainText("Fix the HUD resize");
  await expect(choices.first()).toContainText("manages 2 agents");
  for (const title of ["Master", "Checkout copy"]) await expect(choices.filter({ hasText: title })).toHaveCount(0);
  await expect(choices.filter({ hasText: "Web client parity" })).toHaveCount(1);
  await choice(page, "Fix the HUD resize").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".toast")).toHaveText("Added 1 agent to Fix the HUD resize");
  await expect(selectionBar(page)).toHaveCount(0);
  // It shows beneath its manager, and in its own project managed by it.
  await expect(titled(projectGroup(page, "vendetta"), "Checkout copy")).toHaveClass(/row--member/);
  await expect(titled(projectGroup(page, "acme-art.shop"), "Checkout copy").locator(".managed-by")).toHaveText("Managed by Fix the HUD resize");
  await expect(row(page, "Fix the HUD resize").locator(`.team-tag--manager[title="Manager of 3 agents"]`)).toBeVisible();
  // A manager that was not told still has its new member.
  await fetch(`${MOCK}/fail?request=notice&message=${encodeURIComponent("It is waiting on an approval")}`);
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Product photos" }).click();
  await selectionBar(page).getByRole("button", { name: "Add to Manager…" }).click();
  await choice(page, "Fix the HUD resize").click();
  await expect(page.locator(".toast--warning")).toContainText("was not told: It is waiting on an approval");
  await expect(row(page, "Fix the HUD resize").locator(`.team-tag--manager[title="Manager of 4 agents"]`)).toBeVisible();
});

test("removes agents from their manager, and confirms before dissolving a team", async ({ page }) => {
  await open(page);
  // A member's own menu.
  await row(page, "Resumed audit").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Remove from Fix the HUD resize’s Team" }).click();
  await expect(page.locator(".toast")).toHaveText("Removed from Fix the HUD resize's team");
  await expect(row(page, "Resumed audit")).not.toHaveClass(/row--member/);
  await expect(row(page, "Fix the HUD resize").locator(`.team-tag--manager[title="Manager of 1 agent"]`)).toBeVisible();
  // A selection with a manager: it may join a team, and its team ends only once confirmed.
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Fix the HUD resize" }).click();
  const bar = selectionBar(page);
  await expect(bar.getByRole("button", { name: "New Manager" })).toBeEnabled();
  await expect(bar.getByRole("button", { name: "Add to Manager…" })).toBeEnabled();
  await bar.getByRole("button", { name: "Remove from Manager" }).click();
  const confirm = page.getByRole("dialog", { name: "Stop managing Fix the HUD resize's team?" });
  await expect(confirm.locator(".confirm__items li")).toHaveText(["Fix the HUD resize: 1 agent"]);
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(row(page, "Web client parity")).toHaveClass(/row--member/);
  await bar.getByRole("button", { name: "Remove from Manager" }).click();
  await page.getByRole("dialog", { name: "Stop managing Fix the HUD resize's team?" }).getByRole("button", { name: "Stop Managing" }).click();
  await expect(page.locator(".toast")).toHaveText("Stopped managing");
  await expect(projectGroup(page, "vendetta").locator(".row--member")).toHaveCount(0);
  await expect(row(page, "Fix the HUD resize").locator(".team-tag--manager")).toHaveCount(0);
  await expect(bar).toHaveCount(0);
});

test("stops a manager managing from its menu, once confirmed", async ({ page }) => {
  await open(page);
  await row(page, "Fix the HUD resize").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Stop Managing" }).click();
  const confirm = page.getByRole("dialog", { name: "Stop managing Fix the HUD resize's team?" });
  await expect(confirm).toContainText("2 agents leave the team");
  await confirm.getByRole("button", { name: "Stop Managing" }).click();
  await expect(page.locator(".toast")).toHaveText("Stopped managing");
  await expect(projectGroup(page, "vendetta").locator(".row--member")).toHaveCount(0);
  // The Master's menu never offers it.
  await row(page, "Master").first().click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Stop Managing" })).toHaveCount(0);
  await expect(page.getByRole("menuitem", { name: /^Remove from / })).toHaveCount(0);
});

test("selects a range with Shift, and Escape stops selecting", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Release notes" }).click();
  await page.getByRole("checkbox", { name: "Select Fix the HUD resize" }).click({ modifiers: ["Shift"] });
  const bar = selectionBar(page);
  await expect(bar).toContainText("2 selected");
  await page.getByRole("checkbox", { name: "Select Fix the HUD resize" }).click();
  await expect(bar).toContainText("1 selected");
  await page.keyboard.press("Escape");
  await expect(bar).toHaveCount(0);
  await expect(page.locator(".sidebar").getByRole("checkbox")).toHaveCount(0);
  // Rows open their chats again.
  await row(page, "Release notes").click();
  await expect(page.getByRole("main", { name: "Release notes" })).toBeVisible();
});

test("chooses an agent or a manager in the new-agent flow, a manager starting only when asked", async ({ page }) => {
  await open(page);
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await expect(screen.getByRole("button", { name: "Type: Agent" })).toBeVisible();
  await expect(screen.getByRole("textbox", { name: "Request" })).toHaveCount(0);
  await screen.getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
  const request = screen.getByRole("textbox", { name: "Request" });
  await expect(request).toBeVisible();
  // Picking its project starts nothing: the request comes first.
  await screen.getByRole("button", { name: /^Project: / }).click();
  await screen.getByRole("textbox", { name: "Find a project" }).fill("dot");
  await screen.getByRole("option", { name: /^dot/ }).click();
  await expect(page.locator(".toast")).toHaveCount(0);
  await request.fill("Set up the dotfiles repo.");
  // Its start fails: its chat says so, with Retry, and its row stays.
  await fetch(`${MOCK}/start?scenario=failed&step=200`);
  await screen.getByRole("button", { name: "Start in dot" }).click();
  await expect(screen).toHaveCount(0);
  await expect(page.locator(".chat .start .start__title")).toHaveText("The manager didn't start");
  await expect(page.locator(".chat .start").getByRole("button", { name: "Retry" })).toBeVisible();
  const manager = projectGroup(page, "dot").locator(".row", { hasText: "New manager" });
  await expect(manager.locator(`.team-tag--manager[title="Manager of 0 agents"]`)).toBeVisible();
});

/** A segmented choice's options and the one that is on. */
async function segments(dialog: ReturnType<Page["getByRole"]>, name: string) {
  const group = dialog.getByRole("radiogroup", { name, exact: true });
  return { options: await group.getByRole("radio").allTextContents(), on: await group.getByRole("radio", { checked: true }).textContent() };
}

/** On the new chat screen: picks a provider from its chip. */
async function pickProvider(page: Page, name: string) {
  await page.getByRole("dialog", { name: "New chat" }).getByRole("button", { name: /^Provider: / }).click();
  await page.getByRole("menuitemradio", { name, exact: true }).click();
}

/** On the new chat screen: opens the model and effort chip's dialog. */
async function choices(page: Page) {
  await page.getByRole("dialog", { name: "New chat" }).getByRole("button", { name: /^Model and effort/ }).click();
  const dialog = page.getByRole("dialog", { name: "Model and effort" });
  await expect(dialog).toBeVisible();
  return dialog;
}
const closeChoices = (page: Page) => page.getByRole("dialog", { name: "Model and effort" }).getByRole("button", { name: "Done" }).click();

/** On the new chat screen: picks a project from its menu. */
async function pickProject(page: Page, name: string) {
  const screen = page.getByRole("dialog", { name: "New chat" });
  await screen.getByRole("button", { name: /^Project: / }).click();
  await screen.getByRole("textbox", { name: "Find a project" }).fill(name);
  await screen.getByRole("option", { name: new RegExp(`^${name}`) }).click();
}

test("starts an agent on a model and effort of its provider's, sending only what was chosen", async ({ page }) => {
  await open(page);
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  // The server's default provider, Claude, suggests its models.
  let dialog = await choices(page);
  expect(await segments(dialog, "Model")).toEqual({ options: ["Default", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"], on: "Default" });
  expect(await segments(dialog, "Effort")).toEqual({ options: ["Default", "low", "medium", "high", "xhigh", "max"], on: "Default" });
  if (process.env.COMPOSER_SHOTS) await page.screenshot({ path: `${process.env.COMPOSER_SHOTS}/new-chat-models.png` });
  // A provider keeps only what it has: an effort it takes, never another's model.
  await dialog.getByRole("radiogroup", { name: "Effort" }).getByRole("radio", { name: "high", exact: true }).click();
  await dialog.getByRole("radio", { name: "Opus 5.5" }).click();
  await closeChoices(page);
  await expect(screen.getByRole("button", { name: /^Model and effort/ })).toHaveAccessibleName("Model and effort: Opus 5.5, high");
  await pickProvider(page, "Codex");
  dialog = await choices(page);
  expect(await segments(dialog, "Model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect(await segments(dialog, "Effort")).toEqual({ options: ["Default", "minimal", "low", "medium", "high", "xhigh"], on: "high" });
  await closeChoices(page);
  await pickProvider(page, "OMP");
  dialog = await choices(page);
  expect((await segments(dialog, "Effort")).on).toBe("high");
  await dialog.getByRole("radiogroup", { name: "Effort" }).getByRole("radio", { name: "max" }).click();
  await closeChoices(page);
  await pickProvider(page, "Codex");
  dialog = await choices(page);
  expect((await segments(dialog, "Effort")).on).toBe("Default");
  await closeChoices(page);
  // OpenCode takes no effort.
  await pickProvider(page, "OpenCode");
  dialog = await choices(page);
  await expect(dialog.getByRole("radiogroup", { name: "Effort" })).toHaveCount(0);
  await closeChoices(page);
  // Any other model can be typed, as one word.
  await pickProvider(page, "Claude");
  dialog = await choices(page);
  await dialog.getByRole("radio", { name: "Other…" }).click();
  const model = dialog.getByLabel("Model name");
  await expect(model).toBeFocused();
  await model.fill("two words");
  await expect(dialog.getByText("A model name is one word.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Done" })).toBeDisabled();
  await dialog.getByRole("radiogroup", { name: "Effort" }).getByRole("radio", { name: "xhigh" }).click();
  await model.fill("claude-opus-4-1");
  await closeChoices(page);
  await pickProject(page, "dot");
  await screen.getByRole("textbox", { name: "First message" }).fill("Sort the dotfiles");
  await screen.getByRole("button", { name: "Start in dot" }).click();
  await expect.poll(launched).toEqual([{ project_id: recordId("dot"), provider: "claude", model: "claude-opus-4-1", effort: "xhigh", prompt: "Sort the dotfiles" }]);
  await expect(screen).toHaveCount(0);
  // Left on its defaults, it sends neither.
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent", exact: true }).click();
  dialog = await choices(page);
  expect((await segments(dialog, "Model")).on).toBe("Default");
  await closeChoices(page);
  await screen.getByRole("button", { name: /^Provider: / }).click();
  await page.getByRole("menuitemradio", { name: /^Default/ }).click();
  await pickProject(page, "dot");
  await screen.getByRole("textbox", { name: "First message" }).fill("Again");
  await screen.getByRole("button", { name: "Start in dot" }).click();
  await expect.poll(async () => (await launched()).length).toBe(2);
  expect((await launched())[1]).toEqual({ project_id: recordId("dot"), prompt: "Again" });
});

test("starts a manager on a model and effort, and its team's, sending only the team parts set", async ({ page }) => {
  await open(page);
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  let dialog = await choices(page);
  await expect(dialog.getByRole("radiogroup", { name: "Team model" })).toHaveCount(0);
  await closeChoices(page);
  await screen.getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
  // Default is the config's team choice, named where it has one.
  dialog = await choices(page);
  expect(await segments(dialog, "Team model")).toEqual({ options: ["Default (sonnet)", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"], on: "Default (sonnet)" });
  expect(await segments(dialog, "Team effort")).toEqual({ options: ["Default (high)", "low", "medium", "high", "xhigh", "max"], on: "Default (high)" });
  await closeChoices(page);
  await pickProvider(page, "Codex");
  dialog = await choices(page);
  expect(await segments(dialog, "Team model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect((await segments(dialog, "Team effort")).options[0]).toBe("Default");
  await closeChoices(page);
  await pickProvider(page, "Claude");
  dialog = await choices(page);
  await dialog.getByRole("radiogroup", { name: "Model", exact: true }).getByRole("radio", { name: "Haiku 5.5" }).click();
  await dialog.getByRole("radiogroup", { name: "Effort", exact: true }).getByRole("radio", { name: "low" }).click();
  // Its team runs on a typed model, checked as its own is, and the config's effort.
  await dialog.getByRole("radiogroup", { name: "Team model" }).getByRole("radio", { name: "Other…" }).click();
  const teamModel = dialog.getByLabel("Team model name");
  await expect(teamModel).toBeFocused();
  await teamModel.fill("two words");
  await expect(dialog.getByText("A model name is one word.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Done" })).toBeDisabled();
  await teamModel.fill("claude-opus-4-1");
  await closeChoices(page);
  await pickProject(page, "dot");
  await screen.getByRole("textbox", { name: "Request" }).fill("Tidy the dotfiles");
  await screen.getByRole("button", { name: "Start in dot" }).click();
  await expect(page.getByRole("main", { name: "New claude manager" })).toBeVisible();
  expect(await launched()).toEqual([{ project_id: recordId("dot"), provider: "claude", model: "claude-haiku-5-5", effort: "low", manager: true, task: "Tidy the dotfiles", team: { claude: { model: "claude-opus-4-1" } } }]);
  // Its chat shows what its team runs on.
  await row(page, "New claude manager").click();
  await page.getByRole("main", { name: "New claude manager" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Team model & effort…" }).click();
  const team = page.getByRole("dialog", { name: "Team model & effort" });
  await expect(team.getByLabel("Claude model name")).toHaveValue("claude-opus-4-1");
  expect((await segments(team, "Claude effort")).on).toBe("Default (high)");
  await team.getByRole("button", { name: "Close" }).click();
  // Left on the config's, it sends no team.
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent", exact: true }).click();
  await screen.getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
  await pickProvider(page, "Codex");
  dialog = await choices(page);
  await dialog.getByRole("radiogroup", { name: "Team effort" }).getByRole("radio", { name: "high", exact: true }).click();
  await dialog.getByRole("radiogroup", { name: "Team effort" }).getByRole("radio", { name: "Default" }).click();
  await closeChoices(page);
  await pickProject(page, "dot");
  await screen.getByRole("textbox", { name: "Request" }).fill("Again");
  await screen.getByRole("button", { name: "Start in dot" }).click();
  await expect.poll(async () => (await launched()).length).toBe(2);
  expect((await launched())[1]).toEqual({ project_id: recordId("dot"), provider: "codex", manager: true, task: "Again" });
});

test("finds a project by name or folder from the keyboard, most recently used first", async ({ page }) => {
  await open(page);
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  const button = screen.getByRole("button", { name: /^Project: / });
  await button.click();
  const find = screen.getByRole("textbox", { name: "Find a project" });
  await expect(find).toBeFocused();
  const names = screen.locator(".project-option__name");
  const highlighted = screen.locator(".project-option.is-active .project-option__name");
  // Chats, then the server's order, never alphabetical.
  await expect(names.first()).toHaveText("Chats");
  expect((await names.allTextContents()).slice(0, 5)).toEqual(["Chats", "vendetta", "peak-coach", "homelab", "dot"]);
  await expect(screen.getByRole("option", { name: /^peak-coach/ })).toContainText("~/projects/peak-coach");
  // Names starting with it, then names with it, then folders.
  await find.fill("PE");
  await expect(names).toHaveText(["peak-coach", "recipes", "tax-2026"]);
  await expect(highlighted).toHaveText("peak-coach");
  await find.fill("infra");
  await expect(names).toHaveText(["homelab", "router-firmware"]);
  await find.fill("~/notes");
  await expect(names).toHaveText(["kernel-notes", "recipes"]);
  await find.fill("pe");
  await find.press("ArrowDown");
  await find.press("ArrowDown");
  await expect(highlighted).toHaveText("tax-2026");
  await find.press("ArrowUp");
  await expect(highlighted).toHaveText("recipes");
  await find.press("ArrowDown");
  await find.press("Enter");
  // Enter picks it; the menu closes and nothing starts until Send.
  await expect(button).toHaveAccessibleName("Project: tax-2026");
  await expect(find).toHaveCount(0);
  expect(await launched()).toEqual([]);
});

test("a sandbox agent carries its sandbox's badge in its project's header, chat, and history, on its row while down, dimmed with its state while the sandbox takes no input", async ({ page }) => {
  await open(page, "#/");
  const badge = (scope: ReturnType<Page["locator"]>, name: string) => scope.getByRole("img", { name, exact: true });
  // Local agents have none.
  await expect(row(page, "Checkout copy").locator(".sandbox-mark")).toHaveCount(0);
  // Its project's header marks the sandbox; the row under it leaves the badge out while the sandbox runs, and shows it, dimmed, while it is down.
  await expect(projectGroup(page, "groceries").locator(".project").getByRole("img", { name: "Sandbox groceries", exact: true })).toBeVisible();
  await expect(row(page, "Pantry sync").locator(".sandbox-mark")).toHaveCount(0);
  await fetch(`${MOCK}/sandbox?name=groceries&state=unreachable`);
  await expect(badge(row(page, "Pantry sync"), "Sandbox groceries, unreachable")).toHaveClass(/is-down/);
  await fetch(`${MOCK}/sandbox?name=groceries&state=running`);
  await expect(row(page, "Pantry sync").locator(".sandbox-mark")).toHaveCount(0);
  // A stopped sandbox's conversation is exited, its badge dimmed with the state.
  await page.getByRole("radio", { name: "History" }).click();
  const watering = page.locator(".sidebar .row--history", { hasText: "Watering plan" });
  await expect(badge(watering, "Sandbox garden, stopped")).toBeVisible();
  await expect(badge(watering, "Sandbox garden, stopped")).toHaveClass(/is-down/);
  await expect(badge(watering, "Sandbox garden, stopped")).toContainText("stopped");
  // Out of reach: its last state stays, dimmed.
  await fetch(`${MOCK}/sandbox?name=groceries&state=unreachable`);
  const history = page.locator(".sidebar .row--history", { hasText: "Pantry sync" });
  await expect(badge(history, "Sandbox groceries, unreachable")).toBeVisible();
  await page.goto("/#/topic/t9");
  const chat = page.getByRole("main", { name: "Pantry sync" });
  await expect(badge(chat.locator(".chat__head"), "Sandbox groceries, unreachable")).toBeVisible();
  await fetch(`${MOCK}/sandbox?name=groceries&state=running`);
  await expect(badge(chat.locator(".chat__head"), "Sandbox groceries")).toBeVisible();
  // Its project's own page names the project already: the row leaves the badge out.
  await page.goto("/#/project/groceries");
  const listed = page.getByRole("main", { name: "groceries" }).locator(".row", { hasText: "Pantry sync" });
  await expect(listed).toBeVisible();
  await expect(listed.locator(".sandbox-mark")).toHaveCount(0);
});

test("a sandbox refusal shows the worker's sentence where it was asked, never as something to retry", async ({ page }) => {
  await open(page, "#/topic/t9");
  await fetch(`${MOCK}/sandbox?name=groceries&state=stopped`);
  const chat = page.getByRole("main", { name: "Pantry sync" });
  await expect(chat.getByRole("img", { name: "Sandbox groceries, stopped" })).toBeVisible();
  await page.getByLabel("Message", { exact: true }).fill("Restock the list");
  await page.keyboard.press("Enter");
  const mine = chat.locator(".message--owner", { hasText: "Restock the list" });
  await expect(mine).toContainText("The sandbox groceries is stopped. Resume the conversation to start it.");
  await expect(mine.getByText("Retry")).toHaveCount(0);
  await expect(mine.getByRole("button", { name: "Send again" })).toHaveCount(0);
  await mine.locator(".bubble").click({ button: "right", position: { x: 6, y: 6 } });
  await expect(page.getByRole("menuitem", { name: "Send again" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Discard" }).click();
  await expect(mine).toHaveCount(0);
  // A menu action refused the same way says why, with nothing about it maybe having happened.
  const sentence = "The sandbox groceries is out of reach; nothing was sent.";
  await fetch(`${MOCK}/fail?request=agents.keep&reason=sandbox_unreachable&message=${encodeURIComponent(sentence)}`);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText(sentence);
});

// MARK: The projects view

test("Team model & effort says so when Vendetta lists no providers, and Try again reads them", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/fail?request=agents.options&message=Busy`);
  await row(page, "Fix the HUD resize").click();
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Team model & effort…" }).click();
  const dialog = page.getByRole("dialog", { name: "Team model & effort" });
  await expect(dialog.getByText("Vendetta did not list the providers.")).toBeVisible();
  await expect(dialog.getByText("Loading team settings")).toHaveCount(0);
  await fetch(`${MOCK}/fail?request=agents.options&clear`);
  await dialog.getByRole("button", { name: "Try again" }).click();
  await expect(dialog.getByRole("region")).toHaveText([/^Claude/, /^Codex/, /^OMP/, /^OpenCode/]);
});

test("providers show as their own marks in the chat's header and the new chat's provider choice", async ({ page }) => {
  await open(page, "#/topic/t1");
  const header = page.getByRole("main", { name: "Web client parity" }).locator(".chat__title");
  await expect(header.getByRole("img", { name: "Claude" })).toHaveAttribute("data-provider", "claude");
  await page.getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  const chip = screen.getByRole("button", { name: /^Provider: / });
  // The server's default, Claude, leads the chip by its mark; its name stays the chip's.
  await expect(chip.locator("[data-provider=claude] img:visible")).toHaveCount(1);
  await expect(chip).toHaveAccessibleName("Provider: Claude");
  await chip.click();
  const codex = page.getByRole("menuitemradio", { name: "Codex", exact: true });
  await expect(codex.locator("[data-provider=codex] img:visible")).toHaveCount(1);
  await codex.click();
  await expect(chip.locator("[data-provider=codex]")).toHaveCount(1);
});

test("tags that are no buttons look like none: Manager, declared, and a chat's states are plain labels", async ({ page }) => {
  await open(page, "#/topic/t6");
  const plain = async (selector: string) => {
    const el = page.locator(selector).first();
    await expect(el).toBeVisible();
    const style = await el.evaluate((e) => {
      const s = getComputedStyle(e);
      return { shadow: s.boxShadow, border: s.borderTopStyle === "none" || s.borderTopWidth === "0px", background: s.backgroundColor };
    });
    expect(style, selector).toEqual({ shadow: "none", border: true, background: "rgba(0, 0, 0, 0)" });
  };
  await plain(".sidebar .row .team-tag--manager");
  await plain(".chat__head .q-label");
  await page.evaluate(() => (location.hash = "#/project/billing"));
  await plain(".declared-mark");
  await plain(".project-file__state");
});

// A member's manager on its row's details line opens the manager's chat only where it is drawn:
// a press just past its last letter, just below it, or on the dot before it opens the row's own.
for (const touch of [false, true]) {
  test.describe(touch ? "on a touch screen" : "with a mouse", () => {
    if (touch) test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

    test("History: the member tag's drawn glyph and names open its manager, nothing around them", async ({ page }) => {
      const press = async (x: number, y: number) => (touch ? page.touchscreen.tap(x, y) : page.mouse.click(x, y));
      const history = (title: string) => page.locator(".row--history").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });
      const cases: [string, (names: DOMRect, tag: DOMRect) => [number, number], RegExp][] = [
        ["just past its last letter", (n) => [n.right + 3, n.top + n.height / 2], /#\/topic\/t1$/],
        ["just below it", (n) => [n.left + n.width / 2, n.bottom + 3], /#\/topic\/t1$/],
        ["on the dot before it", (_, t) => [t.left + 3, t.top + t.height / 2], /#\/topic\/t1$/],
        ["on its names", (n) => [n.left + n.width / 2, n.top + n.height / 2], /#\/topic\/t2$/],
        ["on its glyph", (n, t) => [t.left + (n.left - t.left) - 6, n.top + n.height / 2], /#\/topic\/t2$/],
      ];
      for (const [place, at, opens] of cases) {
        await open(page, "#/");
        await page.getByRole("radio", { name: "History" }).click();
        const tag = history("Web client parity").locator(".team-tag--member");
        await expect(tag).toBeVisible();
        const names = (await tag.locator(".team-tag__names").evaluate((el) => el.getBoundingClientRect().toJSON())) as DOMRect;
        const box = (await tag.evaluate((el) => el.getBoundingClientRect().toJSON())) as DOMRect;
        const [x, y] = at(names, box);
        await press(x, y);
        await expect(page, `a press ${place}`).toHaveURL(opens);
      }
    });
  });
}

test("a member's row menu opens its manager", async ({ page }) => {
  await open(page, "#/");
  await page.getByRole("radio", { name: "History" }).click();
  const history = (title: string) => page.locator(".row--history").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });
  await history("Web client parity").click({ button: "right" });
  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitem").nth(1)).toHaveText("Open manager");
  await menu.getByRole("menuitem", { name: "Open manager" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  // The chat list's own menu has it too, where the row is away from its manager: in its own project.
  await page.getByRole("radio", { name: "Chats" }).click();
  const alone = titled(projectGroup(page, "acme-art.shop"), "Changelog sweep");
  await alone.click({ button: "right" });
  await expect(page.getByRole("menu").getByRole("menuitem", { name: "Open manager" })).toBeVisible();
});
