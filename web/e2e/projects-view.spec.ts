// The web client against the mock endpoint: the projects view and audio files.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, projectGroup, titled, launched, projectRow, test, recordId } from "./helpers";

const countsOf = (scope: ReturnType<Page["locator"]>) => scope.locator(".state-counts").first();

test("counts each project's agents by state beside its name in the tree, and starts an agent there from its +", async ({ page }) => {
  await open(page);
  const vendetta = projectGroup(page, "vendetta");
  // What needs the owner first; exited chats and history's exited conversations after.
  await expect(countsOf(vendetta.locator(".project"))).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  await expect(countsOf(vendetta.locator(".project")).locator(".state-dot")).toHaveCount(5);
  // Changelog sweep, whose manager runs in docs-site, counts here too.
  await expect(countsOf(projectGroup(page, "acme-art.shop").locator(".project"))).toHaveAttribute("aria-label", "3 ready, 1 exited");
  await vendetta.getByRole("button", { name: "Start an agent in vendetta" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  // That project, already chosen.
  await expect(screen.getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: vendetta");
  // An agent or a manager, as from the main button.
  await expect(screen.getByRole("button", { name: "Type: Agent" })).toBeVisible();
  await screen.getByRole("textbox", { name: "First message" }).fill("Tidy the README");
  await screen.getByRole("button", { name: "Start in vendetta" }).click();
  await expect.poll(async () => (await launched()).map((l) => l.project_id)).toEqual([recordId("vendetta")]);
});

test("lists projects with their agents by state, remembered, and opens one to its agents and back", async ({ page }) => {
  // Two full reloads and a dozen steps: a busy machine needs more than the default budget.
  test.slow();
  await open(page);
  const layout = page.getByRole("radiogroup", { name: "Layout" });
  await expect(layout.getByRole("radio", { name: "Tree" })).toHaveAttribute("aria-checked", "true");
  await layout.getByRole("radio", { name: "Projects" }).click();
  // Chats, then the tree's order, then projects only history knows, then those only a vendetta.toml names.
  const names = page.locator(".sidebar .project-row .row__title");
  const all = ["Chats", "vendetta", "peak-coach", "groceries", "acme-art.shop", "garden", "docs-site", "billing", "recipes", "shop", "api"];
  await expect(names).toHaveText(all, { timeout: 20_000 });
  await expect(countsOf(projectRow(page, "vendetta"))).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  // Only exited conversations: a chat, or history alone.
  await expect(countsOf(projectRow(page, "garden"))).toHaveAttribute("aria-label", "1 exited");
  await expect(countsOf(projectRow(page, "recipes"))).toHaveAttribute("aria-label", "1 exited");
  // A manager's members count with it, as the tree lists them, at every level: Docs lead, its two, and its sub-manager's two,
  // one running, which keeps both leads team working, and one unknown since its status went stale.
  await expect(countsOf(projectRow(page, "docs-site"))).toHaveAttribute("aria-label", "1 running, 2 team working, 1 ready, 1 unknown");
  // Unread messages stay visible on the project.
  await expect(projectRow(page, "vendetta").locator(".unread-badge, .badge").first()).toBeVisible();
  await expect(page.locator(".sidebar .row--member")).toHaveCount(0);
  // This device remembers the view.
  await page.reload();
  // A reload fetches every module again and reconnects, as open() allows for.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await expect(layout.getByRole("radio", { name: "Projects" })).toHaveAttribute("aria-checked", "true");
  // Projects only history knows come, in their places, once history loads again.
  await expect(names).toHaveText(all, { timeout: 20_000 });
  // A search finds projects by name, any case, anywhere in it.
  const search = page.getByRole("searchbox", { name: "Search projects" });
  await search.fill("SHOP");
  await expect(names).toHaveText(["acme-art.shop", "shop"]);
  await search.fill("");
  // Entered: its agents as the tree lists them, live first, then exited.
  await projectRow(page, "vendetta").locator(".row__link").click();
  const agents = page.locator(".sidebar").getByRole("region", { name: "vendetta", exact: true });
  const titles = agents.locator(".row__title");
  await expect(titles).toHaveText(["Release notes", "Fix the HUD resize", "Resumed audit", "Web client parity", "Health check", "Flaky test triage"]);
  await expect(agents.locator(".row--member")).toHaveCount(2);
  await expect(agents.locator(".row--member .team-tag")).toHaveCount(0);
  await expect(agents.locator(".list__label")).toHaveText("Exited");
  await expect(agents.locator(".project__toggle .state-counts")).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  // A search inside filters its agents: a member without its manager wears its tag.
  const inside = page.getByRole("searchbox", { name: "Search agents in the project" });
  await inside.fill("parity");
  await expect(titles).toHaveText(["Web client parity"]);
  await expect(agents.locator(".row").filter({ hasText: "Web client parity" }).locator(".team-tag--member")).toContainText("Fix the HUD resize");
  await inside.fill("");
  // Opening an agent keeps the project open; reloading too.
  await titled(agents, "Release notes").locator(".row__link").click();
  await expect(page.getByRole("main", { name: "Release notes" })).toBeVisible();
  await page.reload();
  // A reload fetches every module again and reconnects, as open() allows for.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
  await expect(titles.first()).toHaveText("Release notes");
  // Back to the projects.
  await page.getByRole("button", { name: "Back to projects" }).click();
  await expect(names.nth(1)).toHaveText("vendetta");
  // A + on a project starts an agent there.
  await projectRow(page, "docs-site").getByRole("button", { name: "Start an agent in docs-site" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await expect(screen.getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: docs-site");
  // A manager starts there too, the project already chosen.
  await screen.getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
  await screen.getByRole("textbox", { name: "Request" }).fill("Ship the docs");
  await expect(screen.getByRole("button", { name: "Start in docs-site" })).toBeEnabled();
  await screen.getByRole("button", { name: "Cancel" }).click();
  // The tree, as before.
  await layout.getByRole("radio", { name: "Tree" }).click();
  await expect(projectGroup(page, "vendetta").locator(".row--member")).toHaveCount(2);
});

test("counts only chats that are not muted in a project's unread total, a muted chat's own count drawn quiet", async ({ page }) => {
  await open(page, "#/", { chatsLayout: JSON.stringify("projects") });
  // Docs lead's one reply; its muted member's three stay on its own row.
  await expect(projectRow(page, "docs-site").locator(".badge")).toHaveText("1");
  await projectRow(page, "docs-site").locator(".row__link").click();
  const member = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Changelog sweep$/ }) });
  await expect(member.locator(".badge")).toHaveText("3");
  await expect(member.locator(".badge")).toHaveClass(/is-muted/);
  await expect(member.locator(".badge")).toHaveAccessibleName("3 unread, muted");
  const lead = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Docs lead$/ }) });
  await expect(lead.locator(".badge")).not.toHaveClass(/is-muted/);
  // The page title counts none of the muted chats either.
  const title = Number(/^\((\d+)\)/.exec(await page.title())?.[1] ?? 0);
  expect(title).toBeGreaterThan(0);
  await page.getByRole("button", { name: "Back to projects" }).click();
  const rows = await page.locator(".sidebar .project-row .badge").allTextContents();
  const masterBadge = page.locator(".sidebar .row--master .badge");
  const master = (await masterBadge.count()) ? Number(await masterBadge.textContent()) : 0;
  expect(rows.reduce((sum, n) => sum + Number(n), 0) + master).toBe(title);
});

test("a project needing the owner says so on its row, and an emptied project goes back to the list", async ({ page }) => {
  await open(page, "#/", { chatsLayout: JSON.stringify("projects"), chatsProject: JSON.stringify("peak-coach") });
  // At its usage limit, Meal plan sorts after work and before the ready coach.
  await expect(page.locator(".sidebar").getByRole("region", { name: "peak-coach", exact: true }).locator(".row__title")).toHaveText(["Meal plan", "Training coach"]);
  await fetch(`${MOCK}/ask?topic=t7&question=release`);
  await page.getByRole("button", { name: "Back to projects" }).click();
  await expect(projectRow(page, "peak-coach")).toHaveClass(/needs-you/);
  await expect(countsOf(projectRow(page, "peak-coach"))).toHaveAttribute("aria-label", "1 question waiting, 1 usage limit, 1 exited");
  // A remembered project that is gone shows the projects.
  await open(page, "#/", { chatsLayout: JSON.stringify("projects"), chatsProject: JSON.stringify("nowhere") });
  await expect(page.locator(".sidebar .project-row").first()).toBeVisible();
});

test("plays an agent's audio file from its streamed URL, named, and a spoken reply as before", async ({ page }) => {
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const soft = chat.getByRole("group", { name: "Audio chime-1.wav" });
  await expect(soft).toContainText("chime-1.wav");
  await expect(soft).toContainText("0:20");
  // The link's text shows under it; a link named for the file adds nothing.
  await expect(chat.locator(".content", { has: page.getByRole("group", { name: "Audio chime-1.wav" }) })).toContainText("soft");
  await expect(chat.locator(".content", { has: page.getByRole("group", { name: "Audio chime-2.wav" }) }).locator("p.plain")).toHaveCount(0);
  await expect(chat.getByRole("group", { name: "Audio chime-2.wav" })).toBeVisible();
  // Nothing is asked before Play; then a grant, and the player streams ranges of it.
  expect(frames.filter((f) => f.type === "media")).toHaveLength(0);
  await soft.getByRole("button", { name: "Play" }).click();
  const player = soft.locator("audio");
  await expect(player).toHaveAttribute("src", /\/media\/[^/]+\/chime-1\.wav$/);
  await expect.poll(() => page.evaluate(() => (document.querySelector(".audio-file audio") as HTMLAudioElement | null)?.currentTime ?? 0)).toBeGreaterThan(0);
  expect(frames.filter((f) => f.type === "media")).toHaveLength(1);
  // A kept copy is never fetched whole over the socket.
  expect(frames.filter((f) => f.type === "fetch" && f.blob?.startsWith("m-"))).toHaveLength(0);
  const ranges: string[] = await (await fetch(`${MOCK}/media-ranges`)).json();
  expect(ranges.length).toBeGreaterThan(0);
  // The spoken reply plays from its fetched blob, as before.
  await expect(chat.locator(".audio").filter({ hasText: /0:0\d|Spoken reply/ }).first()).toBeVisible();
  await chat.locator(".audio .audio__play").last().click();
  await expect.poll(() => page.evaluate(() => (document.querySelector(".audio-file audio") as HTMLAudioElement | null)?.paused)).toBe(true);
  expect(frames.some((f) => f.type === "fetch" && f.blob?.startsWith("b"))).toBe(true);
});

test("lists the owner's suggestions on a video's subtitle cues under the reply, with each cue's words once its track loads", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/marks?topic=t4`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const list = chat.locator(".marked__note");
  await expect(list).toHaveText([
    "1Change narration cue 3 · Narration“Most people never even drove one.” → “Most never drove one.”",
    "2Remove narration cue 1 · Narration“Most people who hate them never drove one.”too much",
    "3New narration cue after 3, at 0:11.5 · Narration“Link in bio.”",
    "4Change on-screen text cue 1 · On-screen text · EN“50% OFF” → “40% OFF”",
    "5Note on narration cue 2 · Narration“Scroll the comments on any post.”different footage under this line",
  ]);
  // Cue marks are words: no picture, and the video is named.
  await expect(chat.locator(".marked__picture")).toHaveCount(0);
  await expect(chat.locator(".marked__media")).toHaveText("Video intro.mp4");
  expect(errors).toEqual([]);
});

test("an audio file that cannot play asks for its URL once more, then says so", async ({ page }) => {
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const row = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Audio broken.wav" });
  await row.getByRole("button", { name: "Play" }).click();
  await expect(row).toContainText("This audio cannot be played");
  await page.waitForTimeout(1500);
  expect(frames.filter((f) => f.type === "media").length).toBe(2);
});

test("a clock ahead of the server's asks for an audio URL again no sooner than a minute", async ({ page }) => {
  // The page's clock runs 56 minutes ahead: its URL seems to expire within the hour's last five minutes.
  await page.addInitScript(() => {
    const ahead = 56 * 60_000;
    const now = Date.now.bind(Date);
    Date.now = () => now() + ahead;
  });
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/audio?topic=t4`);
  const soft = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Audio chime-1.wav" });
  await soft.getByRole("button", { name: "Play" }).click();
  await expect(soft.locator("audio")).toBeVisible();
  await page.waitForTimeout(2000);
  expect(frames.filter((f) => f.type === "media").length).toBe(1);
});

// MARK: Project files

test("a project whose chats are all gone stays, opens to New agent, and starts one there", async ({ page }) => {
  await open(page, "#/", { chatsLayout: JSON.stringify("projects") });
  await expect(projectRow(page, "vendetta")).toBeVisible();
  // Its only agent auto-deleted, its group stays, and its session still opens agents there.
  await fetch(`${MOCK}/group?name=homelab`);
  const row = projectRow(page, "homelab");
  await expect(countsOf(row)).toHaveAttribute("aria-label", "No agents");
  await row.locator(".row__link").click();
  const agents = page.locator(".sidebar").getByRole("region", { name: "homelab", exact: true });
  await expect(agents.getByText("No agents here")).toBeVisible();
  await agents.getByRole("button", { name: "Start an agent in homelab" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await expect(screen.getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: homelab");
  await screen.getByRole("textbox", { name: "First message" }).fill("Renew the certificates");
  await screen.getByRole("button", { name: "Start in homelab" }).click();
  await expect.poll(async () => (await launched()).map((l) => l.project_id)).toEqual([recordId("homelab")]);
  // The tree lists it too, beneath the projects with agents.
  await page.getByRole("radiogroup", { name: "Layout" }).getByRole("radio", { name: "Tree" }).click();
  await expect(projectGroup(page, "homelab")).toBeVisible();
});

test("New agent from a project Vendetta knows no folder for picks none, never another project", async ({ page }) => {
  await open(page, "#/", { chatsLayout: JSON.stringify("projects") });
  await expect(projectRow(page, "vendetta")).toBeVisible();
  await fetch(`${MOCK}/group?name=aquarium`);
  await projectRow(page, "aquarium").locator(".row__link").click();
  const agents = page.locator(".sidebar").getByRole("region", { name: "aquarium", exact: true });
  await agents.getByRole("button", { name: "Start an agent in aquarium" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  // Once the projects are listed, none is chosen.
  const picker = screen.getByRole("button", { name: /^Project: / });
  await expect(picker).toHaveText("Choose a project");
  await expect(picker).toHaveAccessibleName("Project: none");
  await screen.getByRole("textbox", { name: "First message" }).fill("Feed the fish");
  await expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
});
