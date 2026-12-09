// The web client against the mock endpoint: the overview, starting and resuming, history, renames, and pictures.
import { expect } from "@playwright/test";
import { MOCK, open, row, test } from "./helpers";

test("shows the overview at home and opens what it lists", async ({ page }) => {
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.locator(".dash-verdict")).toHaveText(/^2 agents need you/);
  const needs = overview.getByRole("region", { name: "Needs you" });
  await expect(needs.getByRole("group", { name: "Release notes" })).toBeVisible();
  await expect(needs.getByText("Which breakpoint should the HUD use?")).toBeVisible();
  await expect(overview.getByRole("region", { name: "Working" }).getByRole("group", { name: "Web client parity" })).toBeVisible();
  // A ready agent shows its last reply.
  await expect(overview.getByRole("region", { name: "Ready" }).getByRole("group", { name: "Checkout copy" }).locator(".dash-card__line")).toHaveText(/^Copy audit/);
  await expect(overview.getByRole("list", { name: "Notices" }).getByText("Needs recovery")).toBeVisible();
  const today = overview.getByRole("region", { name: "Coming up" }).getByRole("button", { name: "Today's tasks" });
  await expect(today).toContainText("Renew the domain");
  await expect(today).toContainText("overdue");
  await expect(today).not.toContainText("Call the accountant");
  await expect(overview.getByRole("region", { name: "Ended today" }).getByRole("group", { name: "Personal coach" })).toBeVisible();
  await needs.getByRole("group", { name: "Fix the HUD resize" }).locator(".dash-card__title").click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(overview.locator(".dash-verdict")).toHaveText(/^2 agents need you/);
  await overview.getByRole("list", { name: "Notices" }).getByText("Research Tesla news.").click();
  await expect(page).toHaveURL(/#\/schedule\/tesla-news$/);
});

test("acts on an agent from its card's menu as from its chat row", async ({ page }) => {
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  // A right click offers its chat, its terminal, Restart, and Stop, which stops it after confirming.
  await overview.getByRole("group", { name: "Web client parity", exact: true }).click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Open chat", "View terminal", "Restart agent", "Stop agent"]);
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  // It ended today.
  await expect(overview.getByRole("region", { name: "Ended today" }).getByRole("group", { name: "Web client parity" })).toBeVisible();
});

test("opens the overview on a phone, where home is the chat list", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview).toBeHidden();
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(page).toHaveURL(/#\/p\/dashboard\/overview$/);
  await expect(overview.getByRole("tablist", { name: "Lanes" })).toBeVisible();
  await expect(overview.getByRole("tabpanel", { name: "Needs you" }).getByRole("group", { name: "Release notes" })).toBeInViewport();
  await page.getByRole("link", { name: "Chats" }).click();
  await expect(overview).toBeHidden();
});

test("says a one-time run has passed instead of adding it", async ({ page }) => {
  await open(page, "#/schedules/vendetta");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("past-once");
  await dialog.getByRole("radio", { name: "Once" }).click();
  await dialog.getByLabel("Prompt").fill("Say hello");
  await dialog.getByLabel("At", { exact: true }).fill("2020-01-02T09:00");
  await expect(dialog.getByText(/has passed$/)).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Add" })).toBeDisabled();
  const later = new Date(Date.now() + 2 * 86_400_000);
  const local = new Date(later.getTime() - later.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
  await dialog.getByLabel("At", { exact: true }).fill(local);
  await expect(dialog.getByText(/has passed$/)).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Add" })).toBeEnabled();
});

test("fills a new schedule's folder from its project, until one is typed", async ({ page }) => {
  await open(page, "#/schedules/vendetta");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Project")).toHaveValue("vendetta");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/home/me/projects/vendetta");
  await dialog.getByLabel("Project").fill("dot");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/home/me/projects/dot");
  await dialog.getByLabel("Folder").fill("/srv/elsewhere");
  await dialog.getByLabel("Project").fill("vendetta");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/srv/elsewhere");
});

test("shows an agent still starting with a loader in its row, chat, history, and its overview card", async ({ page }) => {
  await open(page);
  const starting = row(page, "Resumed audit");
  await expect(starting.locator(".state-dot.is-starting")).toBeVisible();
  await expect(starting.locator(".row__subtitle")).toHaveText("Starting…");
  await expect(page.getByRole("main", { name: "Overview" }).getByRole("group", { name: "Resumed audit", exact: true }).locator(".dash-card__head .state-dot.is-starting")).toBeVisible();
  await starting.click();
  const chat = page.getByRole("main", { name: "Resumed audit" });
  const status = chat.locator(".chat__title p");
  await expect(status).toContainText("Starting…");
  await expect(status.locator(".state-dot.is-starting")).toBeVisible();
  // Its transcript is still on its way, so the chat does not read as empty.
  await expect(chat.getByRole("heading", { name: "Starting…" })).toBeVisible();
  await expect(chat.getByText("No messages yet")).toHaveCount(0);
  await page.getByRole("radio", { name: "History" }).click();
  const entry = page.locator(".row--history").filter({ has: page.locator(".row__title", { hasText: /^Claude$/ }) });
  await expect(entry.locator(".row__state")).toHaveText("Starting…");
  await expect(entry.locator(".row__bottom .state-dot.is-starting")).toBeVisible();
});

test("shows loaders, never empty states, until history, the overview, schedules, and tasks arrive", async ({ page }) => {
  // The chat list reads history at once for its exited counts: it is still loading when the tab opens.
  await open(page, "#/", {}, { "ui_open": 1500, "agents.history": 4000 });
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.getByRole("status", { name: "Reading the overview" })).toBeVisible();
  await expect(overview.locator(".dash-verdict")).toHaveText(/^2 agents need you/);
  await expect(overview.getByRole("status", { name: "Reading the overview" })).toHaveCount(0);
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.getByRole("status", { name: "Loading history" })).toBeVisible();
  await expect(page.getByText("No history yet")).toHaveCount(0);
  await expect(page.locator(".row--history", { hasText: "Personal coach" })).toBeVisible();
  await expect(page.getByRole("status", { name: "Loading history" })).toHaveCount(0);

  await open(page, "#/project/acme-art.shop", {}, { "agents.history": 1500 });
  const project = page.getByRole("main", { name: "acme-art.shop" });
  await expect(project.getByRole("status", { name: "Loading earlier conversations" })).toBeVisible();
  await expect(project.getByRole("region", { name: "Resume" })).toContainText("Old pricing experiment");

  await open(page, "#/schedules", {}, { "schedule.list": 1500 });
  await expect(page.getByRole("status", { name: "Loading schedules" })).toBeVisible();
  await expect(page.getByText("Scheduler running")).toBeVisible();
  await expect(page.getByRole("status", { name: "Loading schedules" })).toHaveCount(0);

  await open(page, "#/tasks", {}, { tasks: 1500 });
  await expect(page.getByRole("status", { name: "Loading tasks" })).toBeVisible();
  await expect(page.locator(".task", { hasText: "Renew the domain" })).toBeVisible();
});

test("shows a resumed conversation starting in history and its chat before Vendetta answers", async ({ page }) => {
  await open(page, "#/", {}, { "agents.resume": 1500 });
  await fetch(`${MOCK}/exit?topic=t5`);
  // It has unread replies, so it stays listed until read.
  await row(page, "Product photos").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Mark as read" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  await page.getByRole("radio", { name: "History" }).click();
  const entry = page.locator(".row--history", { hasText: "Product photos" });
  await expect(entry.locator(".row__resume")).toBeVisible();
  await entry.locator(".row__link").click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(entry.locator(".row__resume")).toHaveCount(0);
  await expect(entry.locator(".row__state")).toHaveText("Starting…");
  await expect(entry.locator(".row__bottom .state-dot.is-starting")).toBeVisible();
  await page.getByRole("radio", { name: "Chats" }).click();
  const chatRow = row(page, "Product photos");
  // Its dot says it is starting; its line keeps the chat's newest message, as on iOS.
  await expect(chatRow.locator(".state-dot.is-starting")).toBeVisible();
  await expect(chatRow.locator(".row__subtitle")).toHaveText("products.csv");
  await expect(page.locator(".toast")).toContainText("Resuming Product photos");
  // The agent comes up in the same chat.
  await expect(chatRow.locator(".state-dot.is-starting")).toHaveCount(0, { timeout: 10_000 });
});

test("shows a conversation resumed from the overview as starting until it runs", async ({ page }) => {
  await open(page, "#/", {}, { "agents.resume": 1500 });
  const ended = page.getByRole("main", { name: "Overview" }).getByRole("region", { name: "Ended today" });
  const coach = ended.getByRole("group", { name: "Personal coach" });
  await coach.getByRole("button", { name: "Actions for Personal coach" }).click();
  await page.getByRole("menuitem", { name: "Resume" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(coach.locator(".state-dot.is-starting")).toBeVisible();
  // Starting, it offers no Resume again.
  await expect(coach.getByRole("button", { name: "Actions for Personal coach" })).toHaveCount(0);
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Personal coach" }).locator(".row__state")).toHaveText("Starting…");
  // Once it runs, it is no longer an ended conversation, and it has its chat.
  await expect(ended.getByText("Personal coach")).toHaveCount(0, { timeout: 10_000 });
  await page.getByRole("radio", { name: "Chats" }).click();
  await expect(row(page, "Personal coach")).toBeVisible();
});

test("moves a conversation to the top of History with a fresh age when its turn ends", async ({ page }) => {
  await open(page);
  await page.getByRole("radio", { name: "History" }).click();
  const live = page.locator(".row--history:not(.is-exited)");
  const pantry = live.filter({ has: page.locator(".row__title", { hasText: /^Pantry sync$/ }) });
  await expect(pantry.locator(".row__time")).not.toHaveText("now");
  await expect(live.nth(1).locator(".row__title")).not.toHaveText("Pantry sync");
  // A turn starts and ends with History open: only its chat's topic events reach the app.
  await fetch(`${MOCK}/state?topic=t9&state=running`);
  await fetch(`${MOCK}/state?topic=t9&state=idle`);
  // Right after the running agent (the muted one starting sits below), with the age the worker now lists.
  await expect(live.nth(1).locator(".row__title")).toHaveText("Pantry sync");
  await expect(pantry.locator(".row__time")).toHaveText("now");
});

test("reads a conversation as exited again when resuming it fails", async ({ page }) => {
  await open(page, "#/", {}, { "agents.resume": 1500 });
  await fetch(`${MOCK}/fail?request=agents.resume&message=${encodeURIComponent("The project session is gone")}`);
  await page.getByRole("radio", { name: "History" }).click();
  const coach = page.locator(".row--history", { hasText: "Personal coach" });
  await coach.locator(".row__link").click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(coach.locator(".row__state")).toHaveText("Starting…");
  await expect(page.locator(".toast")).toHaveText("The project session is gone");
  await expect(coach.locator(".row__resume")).toBeVisible();
  await expect(coach.locator(".row__state")).toHaveCount(0);
});

test("deletes an exited conversation from History with its chat, after saying what goes", async ({ page }) => {
  await open(page, "#/", { showExited: "true" }, { "agents.delete_plan": 1000, "agents.delete": 1000 });
  await fetch(`${MOCK}/exit?topic=t5`);
  await expect(row(page, "Product photos")).toBeVisible();
  await page.getByRole("radio", { name: "History" }).click();
  // Live conversations are deleted from their chats; only exited ones offer it here.
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).locator(".row__link")).toBeVisible();
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).getByRole("button", { name: "Delete Checkout copy" })).toHaveCount(0);
  const entry = page.locator(".row--history", { hasText: "Product photos" });
  await entry.hover();
  await entry.getByRole("button", { name: "Delete Product photos" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toHaveText("Delete Product photos?");
  await expect(dialog).toContainText("Files on disk stay.");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(entry.getByRole("status", { name: "Deleting Product photos" })).toBeVisible();
  await expect(entry).toHaveCount(0);
  await expect(page.locator(".toast")).toHaveText("Deleted Product photos");
  await page.getByRole("radio", { name: "Chats" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
  // Listed again, history no longer has it.
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Personal coach" })).toBeVisible();
  await expect(page.locator(".row--history", { hasText: "Product photos" })).toHaveCount(0);
});

test("keeps an exited conversation when its deletion is cancelled or refused", async ({ page }) => {
  const sent: string[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === "delete") sent.push(JSON.stringify(frame.args));
      } catch {}
    }),
  );
  await open(page);
  await page.getByRole("radio", { name: "History" }).click();
  const entry = page.locator(".row--history", { hasText: "Old pricing experiment" });
  await entry.hover();
  await entry.getByRole("button", { name: "Delete Old pricing experiment" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toHaveText("Delete Old pricing experiment?");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(entry).toBeVisible();
  expect(sent).toEqual([]);
  // A refusal is shown as is, and the conversation stays.
  await fetch(`${MOCK}/fail?request=agents.delete&message=${encodeURIComponent("This conversation or its chats changed; review the deletion again")}`);
  await entry.hover();
  await entry.getByRole("button", { name: "Delete Old pricing experiment" }).click();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(page.locator(".toast--error")).toHaveText("This conversation or its chats changed; review the deletion again");
  await expect(entry).toBeVisible();
  await expect(entry.getByRole("button", { name: "Delete Old pricing experiment" })).toHaveCount(1);
  // Without a chat, by its conversation key.
  expect(sent).toEqual([JSON.stringify({ conversation_key: "k-old" })]);
});

test("shows a rename as pending until Vendetta answers", async ({ page }) => {
  await open(page, "#/topic/t4", {}, { "agents.rename": 1500 });
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill("Shop checkout");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(row(page, "Checkout copy").getByRole("status", { name: "Renaming" })).toBeVisible();
  await expect(page.locator(".chat__head").getByRole("status", { name: "Renaming" })).toBeVisible();
  await expect(row(page, "Shop checkout")).toBeVisible();
  await expect(page.getByRole("status", { name: "Renaming" })).toHaveCount(0);
});

test("sets a chat's picture to an emoji or an uploaded image wherever the chat shows, and removes it", async ({ page }) => {
  const pictures: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === "avatar") pictures.push(frame.args);
      } catch {}
    }),
  );
  await open(page, "#/topic/t4", {}, { "agents.avatar": 800 });
  const listed = row(page, "Checkout copy").locator(".chat-mark");
  const header = page.locator(".chat__head .chat-mark");
  // No picture: the state alone, without initials.
  await expect(listed).toHaveText("");
  await expect(listed.locator(".state-dot")).toHaveCount(1);
  // Typed or pasted, only the last emoji stays.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { level: 2 })).toHaveText("Chat picture");
  await expect(dialog.getByRole("heading", { level: 3 })).toHaveText(["Smileys & people", "Animals & nature", "Food", "Activities & travel", "Objects & tools", "Symbols"]);
  expect(await dialog.locator(".picture__pick").count()).toBeGreaterThanOrEqual(150);
  await expect(dialog.getByRole("button", { name: "Remove picture" })).toHaveCount(0);
  const field = dialog.getByRole("textbox", { name: "Any other emoji" });
  await field.fill("hi 🦊 there 🚀");
  await expect(field).toHaveValue("🚀");
  await field.pressSequentially("ab");
  await expect(field).toHaveValue("🚀");
  await expect(dialog.locator(".picture__preview .avatar__emoji")).toHaveText("🚀");
  await dialog.getByRole("button", { name: "Use emoji" }).click();
  await expect(dialog.getByRole("button", { name: "Use emoji" })).toHaveAttribute("aria-busy", "true");
  await expect(dialog).toHaveCount(0);
  await expect(listed.locator(".avatar__emoji")).toHaveText("🚀");
  await expect(listed.locator(".state-dot")).toHaveCount(1);
  await expect(header.locator(".avatar__emoji")).toHaveText("🚀");
  await expect(page.locator(".inspector__card .avatar__emoji")).toHaveText("🚀");
  // From the chat's own menu, a listed emoji is the picture at once.
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await expect(field).toHaveValue("");
  await expect(dialog.getByRole("button", { name: "🚀", exact: true })).toHaveAttribute("aria-pressed", "true");
  const fox = dialog.getByRole("region", { name: "Animals & nature" }).getByRole("button", { name: "🦊", exact: true });
  await fox.click();
  await expect(fox).toHaveAttribute("aria-busy", "true");
  await expect(dialog).toHaveCount(0);
  await expect(header.locator(".avatar__emoji")).toHaveText("🦊");
  await expect(listed.locator(".avatar__emoji")).toHaveText("🦊");
  // A file that is no image is refused here.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await dialog.locator("input[type=file]").setInputFiles({ name: "broken.png", mimeType: "image/png", buffer: Buffer.from("not an image") });
  await expect(page.locator(".toast--error")).toHaveText("That file is not an image this browser can read.");
  await expect(dialog).toBeVisible();
  // An uploaded image goes as its centered square, at most 512 a side, in JPEG.
  const png = await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 900;
    canvas.height = 600;
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#d22";
    context.fillRect(0, 0, 900, 600);
    context.fillStyle = "#22d";
    context.fillRect(150, 0, 600, 600);
    return canvas.toDataURL("image/png").split(",")[1];
  });
  await dialog.locator("input[type=file]").setInputFiles({ name: "me.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await expect(dialog).toHaveCount(0);
  const image = listed.locator("img.avatar__image");
  await expect(image).toBeVisible();
  await expect(header.locator("img.avatar__image")).toBeVisible();
  const shown = await image.evaluate((img: HTMLImageElement) => {
    const canvas = document.createElement("canvas");
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    const context = canvas.getContext("2d")!;
    context.drawImage(img, 0, 0);
    // A corner of the square: the red sides were cropped away.
    const [r, , b] = context.getImageData(2, 2, 1, 1).data;
    return { width: img.naturalWidth, height: img.naturalHeight, blue: b > 150 && r < 100 };
  });
  expect(shown).toEqual({ width: 512, height: 512, blue: true });
  const sent = pictures.at(-1)!;
  expect(sent.mime).toBe("image/jpeg");
  expect(String(sent.image).startsWith("data:")).toBe(false);
  expect([...Buffer.from(String(sent.image), "base64").subarray(0, 3)]).toEqual([0xff, 0xd8, 0xff]);
  // History shows it too, and so does the chat list after a reload.
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).locator("img.avatar__image")).toBeVisible();
  await page.getByRole("radio", { name: "Chats" }).click();
  await page.reload();
  await expect(row(page, "Checkout copy").locator("img.avatar__image")).toBeVisible();
  // Removing it brings back the initials.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await expect(dialog.locator(".picture__preview img.avatar__image")).toBeVisible();
  await dialog.getByRole("button", { name: "Remove picture" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(listed).toHaveText("");
  await expect(listed.locator("img")).toHaveCount(0);
  expect(pictures.at(-1)).toEqual({ topic: "t4" });
});

test("gives Master's chat a picture, but not the root chat", async ({ page }) => {
  await open(page, "#/topic/master");
  await page.getByRole("main", { name: "Master" }).getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Rename" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Change picture…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "🤖", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(row(page, "Master").locator(".chat-mark.is-master .avatar__emoji")).toHaveText("🤖");
  await expect(page.locator(".chat__head .avatar__emoji")).toHaveText("🤖");
  await page.goto("/#/root");
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Agents" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Change picture…" })).toHaveCount(0);
});
