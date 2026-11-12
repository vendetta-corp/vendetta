// The web client against the mock endpoint: the overview, starting and resuming, history, renames, and pictures.
import { expect, test } from "@playwright/test";
import { MOCK, open, row, canvasWindow, terminalView } from "./helpers";

test("shows the overview at home and opens what it lists", async ({ page }) => {
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.getByRole("heading", { name: "2 agents need you" })).toBeVisible();
  const needs = overview.getByRole("region", { name: "Needs you" });
  await expect(needs.getByText("Release notes")).toBeVisible();
  await expect(needs.getByText("Which breakpoint should the HUD use?")).toBeVisible();
  // Working and ready agents are on the canvas beside it, and listed too, as on a phone.
  await expect(canvasWindow(page, "Web client parity")).toBeVisible();
  await expect(overview.getByRole("region", { name: "Working" }).getByText("Web client parity")).toBeVisible();
  await expect(overview.getByRole("region", { name: "Ready" })).toBeVisible();
  await expect(overview.getByRole("region", { name: "Coming up" }).getByText("Needs recovery")).toBeVisible();
  const today = overview.getByRole("region", { name: "Today" });
  await expect(today.getByText("Renew the domain")).toBeVisible();
  await expect(today.getByText("overdue")).toBeVisible();
  await expect(today.getByText("Call the accountant")).toHaveCount(0);
  await today.getByText("Renew the domain").click();
  await expect(page).toHaveURL(/#\/task\/task-1$/);
  await expect(page.getByRole("dialog").getByRole("textbox").first()).toHaveValue("Renew the domain");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(overview.getByRole("region", { name: "Recently ended" }).getByText("Personal coach")).toBeVisible();
  // Resuming launches an agent, so it asks first.
  await overview.getByRole("button", { name: "Resume Personal coach" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Resume Personal coach?" })).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await needs.getByText("Fix the HUD resize").click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(overview.getByRole("heading", { name: "2 agents need you" })).toBeVisible();
  await overview.getByRole("region", { name: "Coming up" }).getByText("Check the cluster and report anything unusual.").click();
  await expect(page).toHaveURL(/#\/schedule\/daily-health-check$/);
});

test("peeks at what agents that need you last said, and at an agent outside tmux on the canvas", async ({ page }) => {
  await open(page, "#/", terminalView);
  const needs = page.getByRole("main", { name: "Overview" }).getByRole("region", { name: "Needs you" }).getByRole("group", { name: "Latest messages" });
  await expect(needs.first().locator(".overview__said").first()).toHaveText("Nothing was submitted. It is waiting for an approval in its terminal.");
  // An agent outside tmux has no screen: its window shows what it last said instead.
  const photos = canvasWindow(page, "Product photos");
  await expect(photos.getByText("Outside tmux · latest messages")).toBeVisible();
  await expect(photos.locator(".overview__said.is-owner")).toHaveText("Export the product photos at 2x for the shop.");
  await expect(photos.getByLabel("Terminal screen")).toHaveCount(0);
  // The peek opens the chat with the rest of the row.
  await needs.first().click();
  await expect(page).toHaveURL(/#\/topic\/t3$/);
});

test("acts on an agent from the overview as from its chat row", async ({ page }) => {
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  // A voice note goes to the agent without leaving the overview.
  await overview.getByRole("button", { name: "Voice note to Release notes" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await page.waitForTimeout(1200);
  await dialog.getByRole("button", { name: "Send" }).click();
  await expect(page.getByText("Voice note sent to Release notes")).toBeVisible();
  await expect(overview).toBeVisible();
  // A window's actions menu has its chat and a voice note first, then the chat row's actions, Interrupt first, and stops it after confirming.
  await canvasWindow(page, "Web client parity").getByRole("button", { name: "Actions for Web client parity" }).click();
  await expect(page.getByRole("menuitem").nth(0)).toHaveText("Open chat");
  await expect(page.getByRole("menuitem").nth(1)).toHaveText("Voice note");
  await expect(page.getByRole("menuitem").nth(2)).toHaveText("Interrupt");
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeEnabled();
  await expect(page.getByRole("menuitem", { name: "Delete agent and chat" })).toBeVisible();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  // It started agents that still run, so it stays on the board, ended.
  await expect(canvasWindow(page, "Web client parity")).toHaveClass(/is-ended/);
  // An idle agent's Interrupt waits for a turn.
  await canvasWindow(page, "Checkout copy").getByRole("button", { name: "Actions for Checkout copy" }).click();
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
});

test("opens the overview on a phone, where home is the chat list", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview).toBeHidden();
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(page).toHaveURL(/#\/overview$/);
  // The board, with its lists in a sheet: working and ready agents too, ready ones by their last reply.
  await expect(overview.locator(".canvas__viewport")).toBeVisible();
  await overview.getByRole("button", { name: /^Lists/ }).click();
  const lists = page.getByRole("dialog", { name: "Overview lists" });
  await expect(lists.getByRole("heading", { name: "2 agents need you" })).toBeVisible();
  const working = lists.getByRole("region", { name: "Working" }).getByRole("group", { name: "Latest messages" });
  await expect(working.locator(".overview__said.is-owner")).toHaveText("Looks good. Keep going and show me the chat first.");
  await expect(working.locator(".overview__said.is-step")).toHaveText("Wiring the ranking into the overview next.");
  const ready = lists.getByRole("region", { name: "Ready" }).getByRole("group", { name: "Latest messages" });
  await expect(ready.first().locator(".overview__said")).toHaveCount(1);
  await lists.getByRole("button", { name: "Done" }).click();
  await page.getByRole("link", { name: "Chats" }).click();
  await expect(overview).toBeHidden();
});

test("says a one-time run has passed instead of adding it", async ({ page }) => {
  await open(page, "#/schedules/muxscope");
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
  await open(page, "#/schedules/muxscope");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Project")).toHaveValue("muxscope");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/home/me/projects/muxscope");
  await dialog.getByLabel("Project").fill("dot");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/home/me/projects/dot");
  await dialog.getByLabel("Folder").fill("/srv/elsewhere");
  await dialog.getByLabel("Project").fill("muxscope");
  await expect(dialog.getByLabel("Folder")).toHaveValue("/srv/elsewhere");
});

test("shows an agent still starting with a loader in its row, chat, history, and its canvas window", async ({ page }) => {
  await open(page);
  const starting = row(page, "Resumed audit");
  await expect(starting.locator(".state-dot.is-starting")).toBeVisible();
  await expect(starting.locator(".row__subtitle")).toHaveText("Starting…");
  await expect(canvasWindow(page, "Resumed audit").locator(".canvas-window__bar .state-dot.is-starting")).toBeVisible();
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
  await open(page, "#/", {}, { "agents.overview": 1500, "agents.history": 4000 });
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.getByRole("status", { name: "Reading the overview" })).toBeVisible();
  await expect(overview.getByRole("heading", { name: "2 agents need you" })).toBeVisible();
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

test("shows a resumed conversation starting in history and its chat before Muxscope answers", async ({ page }) => {
  await open(page, "#/", {}, { "agents.resume": 1500 });
  await fetch(`${MOCK}/exit?topic=t5`);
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
  await expect(chatRow.locator(".row__subtitle")).toHaveText("Starting…");
  await expect(chatRow.locator(".state-dot.is-starting")).toBeVisible();
  await expect(page.locator(".toast")).toContainText("Resuming Product photos");
  // The agent comes up in the same chat.
  await expect(chatRow.locator(".state-dot.is-starting")).toHaveCount(0, { timeout: 10_000 });
  await expect(chatRow.locator(".row__subtitle")).not.toHaveText("Starting…");
});

test("shows a conversation resumed from the overview as starting until it runs", async ({ page }) => {
  await open(page, "#/", {}, { "agents.resume": 1500 });
  const ended = page.getByRole("main", { name: "Overview" }).getByRole("region", { name: "Recently ended" });
  await ended.getByRole("button", { name: "Resume Personal coach" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(ended.getByRole("button", { name: "Resume Personal coach" })).toHaveCount(0);
  await expect(ended.locator(".overview__resuming .state-dot.is-starting")).toBeVisible();
  await expect(ended.locator("li", { hasText: "Personal coach" }).locator(".overview__aside")).toHaveText("Starting…");
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Personal coach" }).locator(".row__state")).toHaveText("Starting…");
  // Once it runs, it is no longer an ended conversation, and it has its chat.
  await expect(ended.getByText("Personal coach")).toHaveCount(0, { timeout: 10_000 });
  await page.getByRole("radio", { name: "Chats" }).click();
  await expect(row(page, "Personal coach")).toBeVisible();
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
  await expect(entry.getByRole("status", { name: "Preparing to delete Product photos" })).toBeVisible();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toHaveText("Delete Product photos?");
  await expect(dialog.locator(".confirm__items li")).toHaveText(["Telegram topic “Product photos”", "App chat “Product photos”"]);
  await expect(dialog).toContainText("The conversation’s files stay on the computer.");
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
        if (frame.type === "agents" && frame.action.startsWith("delete")) sent.push(frame.action);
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
  await expect(dialog.locator(".confirm__items li")).toHaveText(["No chats or topics"]);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(entry).toBeVisible();
  expect(sent).toEqual(["delete_plan"]);
  // A refusal is shown as is, and the conversation stays.
  await fetch(`${MOCK}/fail?request=agents.delete&message=${encodeURIComponent("This conversation or its chats changed; review the deletion again")}`);
  await entry.hover();
  await entry.getByRole("button", { name: "Delete Old pricing experiment" }).click();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(page.locator(".toast--error")).toHaveText("This conversation or its chats changed; review the deletion again");
  await expect(entry).toBeVisible();
  await expect(entry.getByRole("button", { name: "Delete Old pricing experiment" })).toHaveCount(1);
  expect(sent).toEqual(["delete_plan", "delete_plan", "delete"]);
});

test("shows a rename as pending until Muxscope answers", async ({ page }) => {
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
  // History and the overview show it too, and so does the chat list after a reload.
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".row--history", { hasText: "Checkout copy" }).locator("img.avatar__image")).toBeVisible();
  await page.getByRole("radio", { name: "Chats" }).click();
  await page.goto("/#/overview");
  await expect(canvasWindow(page, "Checkout copy").locator(".canvas-window__bar img.avatar__image")).toBeVisible();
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

// MARK: The canvas
