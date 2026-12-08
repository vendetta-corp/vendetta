// The web client against the mock endpoint: mentions, slash commands, settings, scrolling, and links.
import { expect } from "@playwright/test";
import { MOCK, open, projectGroup, row, sentFrames, test } from "./helpers";

test("mentions agents and tasks with @ and sends their references", async ({ page }) => {
  await open(page, "#/topic/t4");
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("@");
  await expect(page.getByRole("listbox", { name: "Mention" })).toBeVisible();
  await field.press("Escape");
  await expect(page.getByRole("listbox", { name: "Mention" })).toHaveCount(0);
  await field.fill("Ask @fix");
  await expect(page.getByRole("option")).toHaveCount(1);
  // The provider shows once history, which carries the conversation key, has loaded.
  await expect(page.getByRole("option")).toContainText(/vendetta(Claude|Codex|Omp)/);
  await field.press("Enter");
  await expect(field).toHaveText("Ask @Fix the HUD resize ");
  await field.pressSequentially("about @renew");
  await page.getByRole("option", { name: /Renew the domain/ }).click();
  await expect(field).toHaveText("Ask @Fix the HUD resize about @Renew the domain ");
  await field.press("Enter");
  // The agent gets the references block; the chat shows the text, each name a link.
  const sent = page.locator(".message--owner", { hasText: "Ask @Fix the HUD resize about @Renew the domain" }).last();
  await expect(sent.locator(".content")).toHaveText("Ask @Fix the HUD resize about @Renew the domain");
  await expect(page.getByText("Vendetta references:")).toHaveCount(0);
  await expect(sent.getByRole("link", { name: "@Renew the domain" })).toHaveAttribute("href", "#/task/task-1");
  // The agent's link opens its chat.
  await sent.getByRole("link", { name: "@Fix the HUD resize" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  await page.goBack();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  // The task's opens it.
  await page.locator(".message--owner", { hasText: "Ask @Fix the HUD resize" }).last().getByRole("link", { name: "@Renew the domain" }).click();
  await expect(page).toHaveURL(/#\/task\/task-1$/);
});

test("suggests the agent's slash commands while one is typed, picked by arrow and Enter, Tab, or a click", async ({ page }) => {
  const frames = sentFrames(page, ["agents", "send"]);
  const asked = () => frames.filter((f) => f.action === "commands").map((f) => f.args);
  await open(page, "#/topic/t4", {}, { "agents.commands": 800 });
  const field = page.getByLabel("Message", { exact: true });
  const list = page.getByRole("listbox", { name: "Commands" });
  await field.fill("/");
  await expect(page.getByText("Loading commands…")).toBeVisible();
  await expect(list).toBeVisible();
  await expect(page.getByText("Loading commands…")).toHaveCount(0);
  // Everything, by name, with arguments; a badge only for commands that aren't the agent's own.
  await expect(list.getByRole("option").first()).toContainText("/add-dir");
  const option = (name: string) => list.getByRole("option", { name: new RegExp(`^/${name}\\b`) });
  await expect(option("compact")).toContainText("<optional custom summarization instructions>");
  await expect(option("compact")).toContainText("Clear conversation history but keep a summary in context");
  await expect(option("compact").locator(".command__source")).toHaveCount(0);
  await expect(option("marketing-skills:copywriting").locator(".command__source")).toHaveText("plugin");
  await expect(option("writing-plans").locator(".command__source")).toHaveText("skill");
  await expect(option("queue").locator(".command__source")).toHaveText("Vendetta");
  // Names starting with what is typed lead, then a part after a dash, then descriptions; the match in bold.
  await field.fill("/re");
  const names = list.locator(".command__name");
  await expect(names.first()).toHaveText("/release-notes");
  expect((await names.allTextContents()).slice(0, 4)).toEqual(["/release-notes", "/rename", "/review", "/security-review"]);
  await expect(names.nth(0).locator("b")).toHaveText("re");
  await expect(names.nth(3).locator("b")).toHaveText("re");
  // Arrows highlight a row and Enter picks it, without sending.
  await expect(field).not.toHaveAttribute("aria-activedescendant");
  for (let i = 0; i < 3; i++) await field.press("ArrowDown");
  await expect(option("review")).toHaveAttribute("aria-selected", "true");
  await expect(field).toHaveAttribute("aria-activedescendant", "command-2");
  await field.press("Enter");
  await expect(field).toHaveText("/review ");
  await expect(field).toBeFocused();
  await expect(list).toHaveCount(0);
  // Tab completes the best match.
  await field.fill("/comp");
  await field.press("Tab");
  await expect(field).toHaveText("/compact ");
  await expect(field).toBeFocused();
  // Escape hides the list until the text changes.
  await field.fill("/in");
  await expect(list).toBeVisible();
  await field.press("Escape");
  await expect(list).toHaveCount(0);
  await field.press("i");
  await expect(list).toBeVisible();
  // A click picks a command and keeps the focus.
  await option("init").click();
  await expect(field).toHaveText("/init ");
  await expect(field).toBeFocused();
  // Nothing matching hides the list.
  await field.fill("/zzz");
  await expect(list).toHaveCount(0);
  expect(frames.filter((f) => f.type === "send")).toEqual([]);
  // With no row highlighted, Enter sends what is typed.
  await field.fill("/context");
  await expect(option("context")).toBeVisible();
  await field.press("Enter");
  await expect(page.locator(".message--owner", { hasText: "/context" })).toBeVisible();
  await expect(field).toHaveText("");
  await expect.poll(() => frames.filter((f) => f.type === "send").map((f) => f.text)).toEqual(["/context"]);
  expect(asked()).toEqual([{ topic: "t4" }]);
});

test("offers no commands in a reply, and asks each chat once until a new connection", async ({ page }) => {
  const frames = sentFrames(page, ["agents"]);
  const asked = () => frames.filter((f) => f.action === "commands").map((f) => f.args);
  await open(page, "#/topic/t4");
  const field = page.getByLabel("Message", { exact: true });
  const list = page.getByRole("listbox", { name: "Commands" });
  // Replies refuse slash commands, so none are offered or asked for.
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Reply" }).click();
  await field.fill("/");
  await expect(page.locator(".composer__reply")).toBeVisible();
  // Two frames later the composer has drawn the text and run its effects.
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await expect(page.getByText("Loading commands…")).toHaveCount(0);
  await expect(list).toHaveCount(0);
  expect(asked()).toEqual([]);
  await page.getByRole("button", { name: "Cancel reply" }).click();
  await expect(list).toBeVisible();
  await expect(list.getByRole("option", { name: /^\/review\b/ })).toBeVisible();
  // Typed again in the same chat, the list is already here.
  await field.fill("");
  await field.fill("/");
  await expect(list).toBeVisible();
  // Another chat asks for its own agent's commands.
  await row(page, "Fix the HUD resize").click();
  await expect(page.getByRole("main", { name: "Fix the HUD resize" })).toBeVisible();
  await expect(field).toHaveText("");
  await field.fill("/");
  await expect(list.getByRole("option", { name: /^\/diff\b/ })).toBeVisible();
  await row(page, "Checkout copy").click();
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await expect(field).toHaveText("/");
  await expect(list.getByRole("option", { name: /^\/review\b/ })).toBeVisible();
  expect(asked()).toEqual([{ topic: "t4" }, { topic: "t2" }]);
  // A new connection drops the lists: the open chat asks again.
  await fetch(`${MOCK}/reset`);
  await expect.poll(asked).toEqual([{ topic: "t4" }, { topic: "t2" }, { topic: "t4" }]);
  await expect(list.getByRole("option", { name: /^\/review\b/ })).toBeVisible();
});

test("shows project task counts at once and follows task changes from elsewhere", async ({ page }) => {
  await open(page);
  await expect(page.getByRole("link", { name: "acme-art.shop tasks, 1" })).toBeVisible();
  await fetch(`${MOCK}/hub-task`);
  await expect(page.getByRole("link", { name: "acme-art.shop tasks, 2" })).toBeVisible();
  await page.getByRole("link", { name: "acme-art.shop tasks, 2" }).click();
  await expect(page.locator(".task", { hasText: "Answer the supplier" })).toBeVisible();
});

test("hides exited agents once read until asked, and search still finds them", async ({ page }) => {
  await open(page);
  await expect(row(page, "Product photos")).toHaveCount(1);
  // Health check has ended already, the stopped sandbox's Watering plan, and billing's paused and failed declared agents.
  await expect(page.getByRole("button", { name: "Show 4 exited agents" })).toBeVisible();
  // Product photos has unread replies: exited, it stays listed, and the toggle counts only hidden agents.
  await fetch(`${MOCK}/exit?topic=t5`);
  await expect(row(page, "Product photos").locator(".badge")).toBeVisible();
  await expect(row(page, "Product photos")).toHaveCount(1);
  await expect(page.getByRole("button", { name: "Show 4 exited agents" })).toBeVisible();
  // Once read, it leaves.
  await row(page, "Product photos").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Mark as read" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  const toggle = page.getByRole("button", { name: "Show 5 exited agents" });
  await toggle.click();
  await expect(row(page, "Product photos")).toHaveCount(1);
  await page.getByRole("button", { name: "Hide exited agents" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Show exited agents" }).click();
  await expect(row(page, "Product photos")).toHaveCount(1);
  await page.getByRole("button", { name: "Hide exited agents" }).click();
  // The search finds them anyway.
  await page.getByLabel("Search chats").click();
  const search = page.getByRole("dialog", { name: "Search" });
  await search.getByRole("combobox").fill("product");
  await expect(search.getByRole("option").filter({ hasText: "Product photos" })).toHaveCount(1);
});

test("opens a project with all its agents from its header", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/topics?group=g-shop&n=4`);
  const group = projectGroup(page, "acme-art.shop");
  await expect(group.getByRole("button", { name: "See all 7 agents" })).toBeVisible();
  await expect(group.locator(".row")).toHaveCount(5);
  await page.locator(".project__toggle", { hasText: "acme-art.shop" }).click();
  await expect(page).toHaveURL(/#\/project\/acme-art\.shop$/);
  const screen = page.getByRole("main", { name: "acme-art.shop" });
  await expect(screen.locator(".screen__head h1")).toHaveText("acme-art.shop");
  // As on iOS, its chats whose manager runs elsewhere are listed too.
  await expect(screen.getByRole("region", { name: "Agents" }).locator(".row")).toHaveCount(7);
  await expect(screen.getByRole("region", { name: "Agents" }).locator(".row", { hasText: "Changelog sweep" })).toHaveCount(1);
  await expect(screen.getByRole("region", { name: "Resume" })).toContainText("Old pricing experiment");
  await expect(screen.getByRole("link", { name: /Tasks 1/ })).toBeVisible();
  await screen.getByRole("button", { name: "Pin project" }).click();
  await expect(screen.getByRole("button", { name: "Unpin project" })).toBeVisible();
  await screen.getByRole("link", { name: /Schedules/ }).click();
  await expect(page).toHaveURL(/#\/schedules\/acme-art\.shop$/);
  await page.getByRole("button", { name: "Hide acme-art.shop's agents" }).click();
  await expect(group.locator(".row")).toHaveCount(0);
});

test("limits how many agents each project lists, from Settings", async ({ page }) => {
  await open(page, "#/settings");
  await fetch(`${MOCK}/topics?group=g-shop&n=4`);
  const group = projectGroup(page, "acme-art.shop");
  await expect(group.locator(".row")).toHaveCount(5);
  await page.getByLabel("Agents per project").selectOption("2");
  await expect(group.locator(".row")).toHaveCount(2);
  await expect(group.getByRole("button", { name: "See all 7 agents" })).toBeVisible();
  await page.reload();
  await expect(group.locator(".row")).toHaveCount(2);
  await page.getByLabel("Agents per project").selectOption("All");
  await expect(group.locator(".row")).toHaveCount(7);
  await expect(group.getByRole("button", { name: /See all/ })).toHaveCount(0);
});

test("See all lists a project's every agent right there, and it stays so until Show fewer", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/topics?group=g-shop&n=4`);
  const group = projectGroup(page, "acme-art.shop");
  await expect(group.locator(".row")).toHaveCount(5);
  await group.getByRole("button", { name: "See all 7 agents" }).click();
  await expect(group.locator(".row")).toHaveCount(7);
  await expect(page).toHaveURL(/#\/$/);
  await expect(group.getByRole("button", { name: /See all/ })).toHaveCount(0);
  // Still so on another screen, and after a reload.
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(group.locator(".row")).toHaveCount(7);
  await page.reload();
  await expect(group.locator(".row")).toHaveCount(7);
  // On the project's own page too, where a link there did nothing.
  await page.locator(".project__toggle", { hasText: "acme-art.shop" }).click();
  await expect(group.locator(".row")).toHaveCount(7);
  await group.getByRole("button", { name: "Show fewer" }).click();
  await expect(group.locator(".row")).toHaveCount(5);
  await expect(group.getByRole("button", { name: "See all 7 agents" })).toBeVisible();
});

test("recolors the app from Settings and keeps the choice", async ({ page }) => {
  await open(page, "#/settings");
  const accent = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--color-accent").trim());
  const original = await accent();
  await page.getByRole("radio", { name: "Teal" }).click();
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBe("teal");
  // The accent eases from one colour to the next.
  await expect.poll(accent).not.toBe(original);
  await page.reload();
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBe("teal");
  await page.getByLabel("Custom color").fill("#cc3366");
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBe("custom");
  await page.getByRole("radio", { name: "Default" }).click();
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBeUndefined();
  await expect.poll(accent).toBe(original);
});

test("shows a task's notes and edits them", async ({ page }) => {
  await open(page, "#/tasks");
  const trip = page.locator(".task", { hasText: "Plan the trip" });
  await expect(trip.locator(".task__notes")).toHaveText(/Flights for 13–17 Mar\s+- Hotel near the venue/);
  await trip.locator(".task__body").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Notes")).toHaveValue("- Flights for 13–17 Mar\n- Hotel near the venue\n- Book the museum tour");
  await dialog.getByLabel("Notes").fill("- Flights booked\n- Hotel near the venue\n");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(trip.locator(".task__notes")).toHaveText(/Flights booked\s+- Hotel near the venue$/);
});

test("opens a chat fully scrolled to its newest message", async ({ page }) => {
  await open(page, "#/topic/t1");
  await expect(page.locator(".message").last()).toBeVisible();
  await page.waitForTimeout(1000);
  const gap = await page.locator(".chat__scroll").evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  expect(gap).toBeLessThan(2);
  const last = await page.locator(".message").last().boundingBox();
  const composer = await page.locator(".composer").boundingBox();
  expect(last!.y + last!.height).toBeLessThanOrEqual(composer!.y);
});

test("a chat whose pages load as it opens still opens at its end", async ({ page }) => {
  // Its pages grow after the chat first scrolled to its end; that scroll's late report is no reader leaving it.
  await page.setViewportSize({ width: 1440, height: 900 });
  for (let attempt = 0; attempt < 4; attempt++) {
    await open(page, "#/topic/t7");
    await expect(page.locator(".page-card iframe")).toHaveCount(2);
    await page.waitForTimeout(2000);
    const gap = await page.locator(".chat__scroll").evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
    expect(gap).toBeLessThan(2);
    await expect(page.getByRole("group", { name: "Alert" })).toBeInViewport();
  }
});

test("a chat opened from a link keeps its end in view as content grows there", async ({ page }) => {
  await open(page, "#/topic/t1");
  const scroller = page.locator(".chat__scroll");
  await expect(page.locator(".message").last()).toBeVisible();
  await page.waitForTimeout(1000);
  await page.locator(".chat__item").last().evaluate((el) => ((el as HTMLElement).style.paddingBottom = "160px"));
  await expect.poll(() => scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
});

test("a thinking block opened at the end grows in place, below what shows", async ({ page }) => {
  await open(page, "#/topic/t1");
  const scroller = page.locator(".chat__scroll");
  await expect(page.locator(".message").last()).toBeVisible();
  await page.waitForTimeout(1000);
  const thinking = page.locator(".message--thinking").first().getByRole("group", { name: "Thinking" });
  const view = (await scroller.boundingBox())!;
  const before = (await thinking.boundingBox())!;
  expect(before.y).toBeGreaterThanOrEqual(view.y);
  expect(before.y + before.height).toBeLessThanOrEqual(view.y + view.height);
  await thinking.locator(".thinking__text").click();
  await expect(thinking.locator(".thinking__text")).not.toHaveClass(/is-clamped/);
  await page.waitForTimeout(300);
  expect((await thinking.boundingBox())!.y).toBeCloseTo(before.y, 0);
  // It grew below what shows.
  const gap = await scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  expect(gap).toBeGreaterThan(0);
});

test("opens a conversation link that arrives before the connection", async ({ page }) => {
  await open(page, "#/tasks");
  const hash = await page.evaluate(async () => {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("k-t4"));
    return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("").slice(0, 32);
  });
  // A fresh load with the link: no history yet and the connection still coming up.
  await page.goto("about:blank");
  await page.goto(`/#/conversation/${hash}`);
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("switches between light and dark", async ({ page }) => {
  await open(page, "#/settings");
  await page.getByRole("radio", { name: /Light/ }).click();
  expect(await page.evaluate(() => document.documentElement.dataset.mode)).toBe("light");
  await page.reload();
  expect(await page.evaluate(() => document.documentElement.dataset.mode)).toBe("light");
  await page.getByRole("radio", { name: /System/ }).click();
  expect(await page.evaluate(() => document.documentElement.dataset.mode)).toBeUndefined();
});

test("steps between chats from the keyboard", async ({ page }) => {
  await open(page, "#/topic/master");
  await page.keyboard.press("Alt+ArrowDown");
  await expect(page).toHaveURL(/#\/topic\/t3/);
});

test("attaches photos by dropping or pasting files", async ({ page }) => {
  await open(page, "#/topic/t5");
  const png = await page.evaluate(async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 40;
    canvas.height = 30;
    canvas.getContext("2d")!.fillRect(0, 0, 40, 30);
    return canvas.toDataURL("image/png").split(",")[1];
  });
  await page.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await page.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "b.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await expect(page.locator(".tray__item")).toHaveCount(2);
  await page.getByRole("button", { name: "Send" }).click();
  await expect(page.locator(".message--owner .images .tile")).toHaveCount(2);
});

test("an MP4 picked from Photos attaches as a video, and a WebM goes as a file and says so", async ({ page }) => {
  await open(page, "#/topic/t5");
  const library = page.locator("input[type=file][accept='image/*,video/*']:not([capture])");
  await library.setInputFiles({ name: "clip.mp4", mimeType: "video/mp4", buffer: Buffer.alloc(4096, 1) });
  await expect(page.locator(".tray__item")).toHaveCount(1);
  await expect(page.locator(".tray__item")).toContainText("clip.mp4");
  await library.setInputFiles({ name: "screen.webm", mimeType: "video/webm", buffer: Buffer.alloc(4096, 1) });
  await expect(page.locator(".toast")).toHaveText("screen.webm goes as a file: only MP4 and MOV videos play in the chat.");
  await expect(page.locator(".tray__item")).toHaveCount(2);
});

test("copies a link from a message's menu", async ({ page }) => {
  await open(page, "#/topic/t1");
  const message = page.locator(".message--agent", { hasText: "the protocol" });
  // A held link keeps the browser's own menu for that link.
  await message.getByRole("link", { name: "the protocol" }).click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Copy link" })).toHaveCount(0);
  await message.locator(".bubble").click({ button: "right", position: { x: 6, y: 6 } });
  await page.getByRole("menuitem", { name: "Copy link" }).click();
  await expect(page.locator(".toast")).toHaveText("Link copied");
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("https://example.com/docs/app-protocol.md");
});

test("sends a refused message again with its photo", async ({ page }) => {
  await open(page, "#/topic/t3");
  const refused = page.locator(".message--owner", { hasText: "Use this screenshot" });
  await expect(refused.locator("img")).toBeVisible();
  await expect(refused.getByLabel("Not taken")).toBeVisible();
  await refused.locator(".bubble").click({ button: "right", position: { x: 6, y: 6 } });
  await page.getByRole("menuitem", { name: "Send again" }).click();
  await expect(refused).toHaveCount(2);
  const again = refused.last();
  await expect(again.locator("img")).toBeVisible();
  await expect(again.getByLabel("Delivered")).toBeVisible();
  // The refused one stays as it was.
  await expect(refused.first().getByLabel("Not taken")).toBeVisible();
});

test("voice links start voice mode with Master or a chat", async ({ page }) => {
  await open(page, "#/tasks");
  await page.evaluate(() => (location.hash = "#/voice"));
  await expect(page.locator(".voice-panel")).toContainText("Master");
  await expect(page).toHaveURL(/#\/tasks$/);
  await page.keyboard.press("Escape");
  await page.evaluate(() => (location.hash = "#/voice/t4"));
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator(".chat .voice-panel")).toBeVisible();
});

test("vendetta:// links in a reply open this app's screens, as on iOS", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/say?topic=t4&text=${encodeURIComponent("Talk at vendetta://voice/t4 or see [your people](vendetta://people).")}`);
  const reply = page.locator(".message", { hasText: "Talk at" });
  await expect(reply.getByRole("link", { name: "vendetta://voice/t4" })).toHaveAttribute("href", "#/voice/t4");
  await reply.getByRole("link", { name: "your people" }).click();
  await expect(page).toHaveURL(/#\/people$/);
  await expect(page.getByRole("heading", { name: "Sharing" })).toBeVisible();
});

test("#/connections opens Settings at Connections", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 500 });
  await open(page, "#/connections");
  await expect(page.getByRole("heading", { name: "Settings" })).toBeAttached();
  await expect(page.getByRole("region", { name: "Connections" })).toBeInViewport();
});

test("names its version and build in settings", async ({ page }) => {
  await open(page, "#/settings");
  await expect(page.locator(".q-ruled", { hasText: "Version" })).toContainText("1.0.0");
});

test("reads a schedule's history when opened straight from its address", async ({ page }) => {
  await open(page, "#/schedule/daily-health-check");
  await expect(page.locator(".run").first()).toBeVisible();
  await expect(page.locator(".run--linked")).toContainText("Prompt sent");
});

test("adds to the queue with Ctrl+Enter", async ({ page }) => {
  await open(page, "#/topic/t1");
  await page.getByLabel("Message", { exact: true }).fill("after this turn");
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".working__queue")).toContainText("1 queued");
});

test("a page's reply from full size sends it, keeps the page open, and leaves the draft", async ({ page }) => {
  await open(page, "#/topic/t2");
  await page.getByLabel("Message", { exact: true }).fill("old draft");
  await page.getByRole("button", { name: "Open full size" }).click();
  const frame = page.frameLocator("dialog iframe");
  await expect(frame.getByRole("button", { name: "Top right" })).toBeVisible();
  // The page's own script, at the end of its body, defines what the button calls.
  await page.waitForTimeout(300);
  expect((await page.locator("dialog iframe").boundingBox())!.height).toBeGreaterThan(400);
  await frame.getByRole("button", { name: "Top right" }).click();
  const panel = page.getByRole("dialog").getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__text")).toHaveText("Use the top right anchor");
  await panel.getByRole("button", { name: "Dismiss" }).click();
  await expect(panel).toHaveCount(0);
  await expect(page.locator("dialog[open]")).toHaveCount(1);
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("old draft");
});

test("opens the chat a notification names by conversation hash", async ({ page }) => {
  await open(page, "#/tasks");
  const hash = await page.evaluate(async () => {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("k-t4"));
    return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("").slice(0, 32);
  });
  await page.evaluate((h) => (location.hash = `#/conversation/${h}`), hash);
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await page.evaluate(() => (location.hash = "#/conversation/" + "0".repeat(32)));
  await expect(page.locator(".toast")).toHaveText("That conversation is no longer in Vendetta’s history");
});
