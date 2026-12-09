// The web client against the mock endpoint: the queue, search, history, new agents, pins, renames, and usage.
import { type Page, expect } from "@playwright/test";
import { MOCK, newChatScreen, open, row, selectionBar, sentFrames, startNewChat, online, test } from "./helpers";

test("queues messages for after the turn, edits and reorders them", async ({ page }) => {
  await open(page, "#/topic/t1");
  await expect(page.locator(".working")).toBeVisible();
  // Not a mode: Queue keeps this one message for after the turn; Ctrl+Enter does too.
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("first queued");
  await page.getByRole("button", { name: "Queue for after this turn" }).click();
  await expect(field).toHaveText("");
  await field.fill("second queued");
  await page.keyboard.press("Control+Enter");
  // While the turn runs, the working line counts the queue, as on iOS: no separate bar.
  await expect(page.locator(".working__queue")).toHaveAccessibleName("2 queued");
  await expect(page.locator(".queue-bar")).toHaveCount(0);
  await page.locator(".working__queue").click();
  const dialog = page.getByRole("dialog");
  await dialog.locator(".queue-item", { hasText: "second queued" }).getByRole("button", { name: "Move up" }).click();
  await expect(dialog.locator(".queue-item__text").first()).toHaveText("second queued");
  await dialog.locator(".queue-item", { hasText: "first queued" }).getByRole("button", { name: "Edit" }).click();
  await dialog.getByLabel("Queued message").fill("first, edited");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.locator(".queue-item__text").last()).toHaveText("first, edited");
  await dialog.locator(".queue-item", { hasText: "second queued" }).getByRole("button", { name: "Remove" }).click();
  await expect(dialog.locator(".queue-item")).toHaveCount(1);
  await expect(page.locator(".inspector").getByText("first, edited")).toBeVisible();
});

test("a queued message with mentions shows its text, and an edit keeps the references it still names", async ({ page }) => {
  const frames = sentFrames(page, ["queue"]);
  await open(page, "#/topic/t1");
  await expect(page.locator(".working")).toBeVisible();
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("Ask @fix");
  await expect(page.getByRole("option")).toContainText(/vendetta(Claude|Codex|Omp)/);
  await field.press("Enter");
  await field.pressSequentially("about @renew");
  await page.getByRole("option", { name: /Renew the domain/ }).click();
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".working__queue")).toHaveAccessibleName("1 queued");
  await page.locator(".working__queue").click();
  const dialog = page.getByRole("dialog");
  // The queue shows what was typed; the references block is the agent's.
  await expect(dialog.locator(".queue-item__text")).toHaveText("Ask @Fix the HUD resize about @Renew the domain");
  await expect(page.getByText("Vendetta references:")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Edit" }).click();
  await expect(dialog.getByLabel("Queued message")).toHaveValue("Ask @Fix the HUD resize about @Renew the domain");
  await dialog.getByLabel("Queued message").fill("Only @Fix the HUD resize, please");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.locator(".queue-item__text")).toHaveText("Only @Fix the HUD resize, please");
  // The edit sent keeps the agent's reference and drops the task's.
  const edit = frames.find((frame) => frame.action === "edit");
  expect(edit?.text).toMatch(/^Only @Fix the HUD resize, please\n\nVendetta references:\n- @Fix the HUD resize: Vendetta agent [^\n]*conversation_key \S+$/);
});

test("the list's search box opens the search, which finds titles, messages, and exited conversations", async ({ page }) => {
  await open(page);
  const box = page.getByLabel("Search chats");
  await expect(box).toHaveAttribute("placeholder", "Chats, projects, messages");
  // Typing in the box opens the search with the letters typed so far.
  await box.click();
  const dialog = page.getByRole("dialog", { name: "Search" });
  const search = dialog.getByRole("combobox");
  await expect(search).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  // The list itself is never filtered in place.
  await expect(box).toHaveValue("");
  await box.pressSequentially("anc");
  await expect(search).toHaveValue("anc");
  await expect(search).toBeFocused();
  await page.keyboard.type("hor");
  await expect(search).toHaveValue("anchor");
  await expect(row(page, "Checkout copy")).toBeVisible();
  const list = dialog.getByRole("listbox");
  // Titles first: messages are searched only once picked.
  await expect(dialog.getByRole("radio", { name: "Titles" })).toHaveAttribute("aria-checked", "true");
  await expect(list).toHaveAttribute("aria-busy", "false");
  await expect(dialog.locator(".is-hit")).toHaveCount(0);
  await dialog.getByRole("radio", { name: "Messages" }).click();
  await expect(search).toHaveAttribute("placeholder", "Messages");
  await expect(dialog.locator(".is-hit", { hasText: "Where should the HUD anchor" })).toBeVisible();
  await expect(search).toBeFocused();
  // A match shows as plain text, as the chat list previews it.
  const master = dialog.locator(".is-hit", { hasText: "Release notes needs an approval" });
  await expect(master).toBeVisible();
  await expect(master).not.toContainText("**");
  await dialog.getByRole("radio", { name: "Titles" }).click();
  await expect(dialog.locator(".is-hit")).toHaveCount(0);
  // Clearing the search forgets the scope: the next one starts on titles.
  await dialog.getByRole("radio", { name: "All", exact: true }).click();
  await expect(dialog.locator(".is-hit").first()).toBeVisible();
  await search.fill("");
  await search.fill("anchor");
  await expect(dialog.getByRole("radio", { name: "Titles" })).toHaveAttribute("aria-checked", "true");
  await expect(list).toHaveAttribute("aria-busy", "false");
  await expect(dialog.locator(".is-hit")).toHaveCount(0);
  // A message found opens its chat.
  await dialog.getByRole("radio", { name: "Messages" }).click();
  await dialog.locator(".is-hit", { hasText: "Where should the HUD anchor" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page).toHaveURL(/#\/topic\//);
  // An exited conversation without a chat is found, and resumes after asking.
  await box.click();
  await search.fill("coach");
  const coach = dialog.locator(".is-resume", { hasText: "Personal coach" });
  await expect(coach).toContainText("Resume");
  await coach.click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(page.locator(".toast")).toContainText("Resuming Personal coach");
  // Down moves through the results; Enter opens the one chosen.
  await box.click();
  await search.fill("checkout");
  await expect(dialog.getByRole("option").first()).toContainText("Checkout copy");
  await search.press("Enter");
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("History filters its own list in place", async ({ page }) => {
  await open(page);
  await page.getByRole("radio", { name: "History" }).click();
  const box = page.getByLabel("Search history");
  await box.fill("coach");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator(".row--history", { hasText: "Personal coach" })).toBeVisible();
  await expect(page.locator(".row--history", { hasText: "Checkout copy" })).toHaveCount(0);
});

test("searches inside a chat and steps between matches", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByRole("main").getByRole("button", { name: "Search in chat" }).click();
  await page.getByRole("textbox", { name: "Search in chat" }).fill("checkout");
  await expect(page.locator(".find__count")).toHaveText(/of \d+/);
  await expect(page.locator(".bubble.is-found")).toHaveCount(1);
  await page.getByRole("button", { name: "Older match" }).click();
  await expect(page.locator(".bubble.is-found")).toHaveCount(1);
});

test("lists history and resumes an exited conversation", async ({ page }) => {
  await open(page);
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".list__label", { hasText: "Live" })).toBeVisible();
  // An agent still starting shows no time rather than one from 1970.
  const starting = page.locator(".row--history").filter({ has: page.locator(".row__title", { hasText: /^Claude$/ }) });
  await expect(starting).toBeVisible();
  await expect(starting.locator(".row__time")).toHaveCount(0);
  await page.locator(".row--history", { hasText: "Personal coach" }).locator(".row__link").click();
  await page.getByRole("dialog").getByRole("button", { name: "Resume" }).click();
  await expect(page.locator(".toast")).toContainText("Resuming Personal coach");
  await page.getByRole("radio", { name: "Chats" }).click();
  await row(page, "Personal coach").click();
  // Its transcript arrives as one batch, in order.
  await expect(page.locator(".message")).toHaveCount(2);
  await expect(page.locator(".message").first()).toContainText("Plan my week");
  await expect(page.locator(".message").last()).toContainText("three training sessions");
});

test("History lists muted agents below the rest, and search ranks them after the unmuted", async ({ page }) => {
  await open(page);
  await page.getByRole("radio", { name: "History" }).click();
  const list = page.locator(".sidebar__list .list");
  await expect(list.locator(".list__label", { hasText: "Muted" })).toBeVisible();
  // Each row after the Muted label is muted, every one before it not: the labels and rows in order.
  const sections = async () =>
    list.locator(":scope > .list__label, :scope > .row--history").evaluateAll((els) =>
      els.map((el) => (el.classList.contains("list__label") ? `# ${el.textContent}` : (el.querySelector(".row__title")?.textContent ?? ""))),
    );
  await expect.poll(async () => (await sections()).includes("Endpoint examples")).toBe(true);
  const shown = await sections();
  const at = shown.indexOf("# Muted");
  expect(shown.slice(at + 1)).toEqual(expect.arrayContaining(["Resumed audit", "Changelog sweep", "API reference lead", "Endpoint examples", "Invoice API", "Ledger tests"]));
  expect(shown.slice(0, at)).toEqual(expect.arrayContaining(["Web client parity", "Docs lead", "Personal coach"]));
  expect(shown.slice(0, at)).not.toContain("Changelog sweep");
  // The Live and Exited labels stay above it, in today's order.
  expect(shown.indexOf("# Live")).toBeLessThan(shown.indexOf("# Exited"));
  expect(shown.indexOf("# Exited")).toBeLessThan(at);
  // A filter keeps the split.
  await page.getByRole("searchbox", { name: "Search history" }).fill("lead");
  await expect.poll(async () => (await sections()).filter((t) => !t.startsWith("# ")).every((t) => / lead$/i.test(t))).toBe(true);
  const filtered = await sections();
  expect(filtered.indexOf("API reference lead")).toBeGreaterThan(filtered.indexOf("# Muted"));
  expect(filtered.indexOf("Docs lead")).toBeLessThan(filtered.indexOf("# Muted"));
  // The search popup: a muted name after the unmuted ones holding the same text.
  await page.getByRole("radio", { name: "Chats" }).click();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("lead");
  const titles = page.getByRole("dialog", { name: "Search" }).getByRole("option").locator(".switcher__title");
  await expect(titles.first()).toBeVisible();
  const ranked = await titles.allTextContents();
  const leads = ranked.filter((t) => / lead$/i.test(t));
  expect(leads.at(-1)).toBe("API reference lead");
  expect(leads).toEqual(expect.arrayContaining(["Docs lead", "Billing lead"]));
});

test("starts a new agent in a project without agents, its chat open and its row there at once", async ({ page }) => {
  await open(page);
  await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  await startNewChat(page, { provider: "Codex", project: "dot" });
  await expect(page.getByRole("main", { name: "New codex" })).toBeVisible();
  expect(new URL(page.url()).hash).toMatch(/^#\/topic\/t\d+$/);
  // Its row, starting as its chat says, with no placeholder before it.
  const dot = page.locator(".sidebar").getByRole("region", { name: "dot", exact: true });
  await expect(dot.locator(".row")).toHaveCount(1);
  await expect(dot.locator(".row .row__status")).toHaveText(/Starting the agent…|Waiting for the agent to take input…/);
  await expect(dot.locator(".row .row__status")).toHaveCount(0, { timeout: 10_000 });
  await expect(dot.locator(".row")).toHaveCount(1);
});

test("opens a new manager's chat at once", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Checkout copy" }).click();
  await selectionBar(page).getByRole("button", { name: "New Manager" }).click();
  await page.getByRole("dialog", { name: "New manager" }).getByRole("button", { name: "Start manager" }).click();
  await expect(page.getByRole("main", { name: "New manager" })).toBeVisible();
});

test("pins projects and chats, and reorders pins", async ({ page }) => {
  await open(page);
  const project = page.locator(".project", { hasText: "acme-art.shop" });
  await project.hover();
  await project.getByRole("button", { name: "Actions for acme-art.shop" }).click();
  await page.getByRole("menuitem", { name: "Pin project" }).click();
  // Chats stays right below the Master, above the pinned project.
  const names = page.locator(".project__name");
  await expect(names.nth(0)).toHaveText("Chats");
  await expect(names.nth(1)).toHaveText("acme-art.shop");
  const top = async (l: ReturnType<Page["locator"]>) => (await l.boundingBox())!.y;
  expect(await top(row(page, "Master").first())).toBeLessThan(await top(names.nth(0)));
  await row(page, "Fix the HUD resize").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Pin", exact: true }).click();
  const mux = page.locator(".group", { hasText: "vendetta" });
  await expect(mux.locator(".row__title").first()).toHaveText("Fix the HUD resize");
  await page.reload();
  await expect(names.nth(0)).toHaveText("Chats");
  await expect(names.nth(1)).toHaveText("acme-art.shop");
  await page.getByRole("button", { name: "More", exact: true }).first().click();
  await page.getByRole("menuitem", { name: "Edit pins" }).click();
  await expect(page.getByRole("dialog").locator(".pins__item")).toHaveCount(2);
});

test("collapses a project and remembers it", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: /acme-art\.shop/ }).first().click();
  await expect(row(page, "Checkout copy")).toHaveCount(0);
  await page.reload();
  await expect(row(page, "Checkout copy")).toHaveCount(0);
});

test("renames an agent from its menus, and an empty name restores its title", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename" }).click();
  const field = page.getByRole("textbox", { name: "Name" });
  await expect(field).toHaveValue("Checkout copy");
  await field.fill("Shop checkout");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(row(page, "Shop checkout")).toBeVisible();
  await row(page, "Shop checkout").click();
  await page.getByRole("main", { name: "Shop checkout" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Rename" }).click();
  await expect(field).toHaveValue("Shop checkout");
  await field.fill("");
  await field.press("Enter");
  await expect(row(page, "Checkout copy")).toBeVisible();
  // Master keeps its name.
  await row(page, "Master").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Rename" })).toHaveCount(0);
});

test("reads a Claude agent's model, context, session, and limits from its chat menu", async ({ page }) => {
  await open(page, "#/topic/t1", {}, { "agents.info": 600 });
  await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const dialog = page.getByRole("dialog", { name: "Web client parity" });
  await expect(dialog.getByText("Reading the agent’s records")).toBeVisible();
  const model = dialog.getByRole("region", { name: "Model" });
  await expect(model.locator(".usage__model-name")).toHaveText("Opus 5.5");
  await expect(model.locator(".usage__effort")).toHaveText("xhigh effort");
  await expect(model.getByText("Claude", { exact: true })).toBeVisible();
  await expect(model.getByText("thinking summarized")).toBeVisible();
  const context = dialog.getByRole("meter", { name: "Context used" });
  await expect(context).toHaveAttribute("aria-valuenow", "71");
  await expect(context).toHaveAttribute("data-fill", "mid");
  await expect(dialog.getByRole("region", { name: "Context" })).toContainText("713k of 1M tokens · 71%");
  const session = dialog.getByRole("region", { name: "This session" });
  await expect(session).toContainText("Input12k");
  await expect(session).toContainText("Output340kof which reasoning 120k");
  await expect(session).toContainText("Cache read51M");
  await expect(session).toContainText("Responses3,848");
  await expect(session).not.toContainText("Cost");
  const limits = dialog.getByRole("region", { name: "Limits" }).locator(".usage__limit");
  await expect(limits).toHaveCount(2);
  await expect(limits.nth(0)).toContainText("5-hour");
  await expect(limits.nth(0)).toContainText("5% used");
  await expect(limits.nth(0)).toContainText("resets in 2h 14m");
  await expect(limits.nth(0)).toContainText("as of 5 min ago");
  await expect(limits.nth(1)).toContainText("Weekly · Opus");
  await expect(limits.nth(1)).toContainText("61% used");
  await expect(limits.nth(1)).toContainText("resets in 3d 4h");
  await expect(dialog.getByRole("meter", { name: "Weekly · Opus" })).toHaveAttribute("data-fill", "mid");
  await expect(dialog.getByRole("region", { name: "Limits" })).toContainText("PlanMax 20x");
  await expect(dialog).toContainText("From the agent’s own records · as of 2 min ago");
  // Refresh asks again, keeping what it shows until the answer comes.
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("button", { name: "Refresh" })).toBeDisabled();
  await expect(model.locator(".usage__model-name")).toHaveText("Opus 5.5");
  await expect(dialog.getByRole("button", { name: "Refresh" })).toBeEnabled();
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);
  // Master has it too; the Vendetta commands chat does not.
  await row(page, "Master").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Usage & Context" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.goto("/#/root");
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Agents" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Usage & Context" })).toHaveCount(0);
});

test("reads a Codex agent's limits from the chat list, and says when a provider keeps no records", async ({ page }) => {
  await open(page);
  await row(page, "Fix the HUD resize").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const dialog = page.getByRole("dialog", { name: "Fix the HUD resize" });
  await expect(dialog.getByText("GPT-5.5 Codex")).toBeVisible();
  await expect(dialog.locator(".usage__effort")).toHaveText("high effort");
  await expect(dialog.getByRole("region", { name: "Context" })).toContainText("182k of 272k tokens · 67%");
  const limits = dialog.getByRole("region", { name: "Limits" });
  await expect(limits.locator(".usage__limit")).toHaveCount(2);
  await expect(limits.locator(".usage__limit").nth(0)).toContainText("resets in 1h 5m");
  await expect(limits.locator(".usage__limit").nth(1)).toContainText("88% used");
  await expect(dialog.getByRole("meter", { name: "Weekly" })).toHaveAttribute("data-fill", "high");
  await expect(limits).toContainText("PlanPro");
  await expect(limits).toContainText("Credits12.40");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  // OMP: its cost, and a context with no known window.
  await row(page, "Release notes").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const omp = page.getByRole("dialog", { name: "Release notes" });
  await expect(omp.getByText("Sonnet 5")).toBeVisible();
  // Named by the harness whose usage it is, not the model's vendor.
  await expect(omp.getByRole("region", { name: "Model" })).toContainText("OMP");
  await expect(omp.getByRole("region", { name: "Context" })).toContainText("48.2k tokens in context");
  await expect(omp.getByRole("meter")).toHaveCount(0);
  await expect(omp.getByRole("region", { name: "This session" })).toContainText("Cost$1.23");
  await expect(omp.getByRole("region", { name: "Limits" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // OpenCode keeps nothing Vendetta reads.
  await row(page, "Product photos").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const unsupported = page.getByRole("dialog", { name: "Product photos" });
  await expect(unsupported.getByText("Vendetta can’t read usage for OpenCode agents yet.")).toBeVisible();
  await expect(unsupported.getByRole("region")).toHaveCount(0);
});

test("shows why usage could not be read, and reads it again", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/fail?request=agents.info&message=${encodeURIComponent("The agent's records are unreadable")}`);
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const dialog = page.getByRole("dialog", { name: "Checkout copy" });
  await expect(dialog.getByRole("alert")).toContainText("The agent's records are unreadable");
  // Said once, in the sheet: no toast repeats it over it.
  await expect(page.locator(".toast")).toHaveCount(0);
  await fetch(`${MOCK}/fail?request=agents.info&clear=1`);
  await dialog.getByRole("button", { name: "Try again" }).click();
  // A Claude agent with nothing recorded yet.
  await expect(dialog.getByRole("region", { name: "Model" })).toContainText("Not recorded");
  await expect(dialog.getByRole("region", { name: "Context" })).toContainText("Not recorded");
  await expect(dialog.getByRole("region", { name: "This session" })).toContainText("Not recorded");
  await expect(dialog.getByRole("alert")).toHaveCount(0);
});

test("keeps usage current while it shows, and says when its figures were read", async ({ page }) => {
  await page.addInitScript(() => {
    let state: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    (window as unknown as { show: (shown: boolean) => void }).show = (shown) => {
      state = shown ? "visible" : "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
    };
  });
  const reads = { count: 0 };
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(typeof payload === "string" ? payload : payload.toString());
        if (frame.type === "agents" && frame.action === "info" && frame.args?.topic === "t1") reads.count++;
      } catch {
        // Not a frame this test counts.
      }
    }),
  );
  const show = (shown: boolean) => page.evaluate((shown) => (window as unknown as { show: (s: boolean) => void }).show(shown), shown);
  await page.clock.install();
  // The inspector hidden, as its own Usage & Context reads too: only the dialog's are counted.
  await open(page, "#/topic/t1", { inspectorOpen: "false" }, { "agents.info": 300 });
  await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const dialog = page.getByRole("dialog", { name: "Web client parity" });
  const updated = dialog.locator(".usage__read");
  const refresh = dialog.getByRole("button", { name: "Refresh" });
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  await expect(dialog).toContainText("· From the agent’s own records · as of 2 min ago");
  expect(reads.count).toBe(1);
  // Every 10 seconds on its own, saying when.
  const opened = (await updated.textContent())!;
  await page.clock.fastForward(10_000);
  await expect.poll(() => reads.count).toBe(2);
  await expect(updated).not.toHaveText(opened);
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  // Not while the page is hidden; at once when it shows again.
  const hidden = (await updated.textContent())!;
  await show(false);
  await page.clock.fastForward(20_000);
  expect(reads.count).toBe(2);
  await show(true);
  // Away over 5 s, the page replaces its link as it shows, and reads once it is back.
  await online(page);
  await expect.poll(() => reads.count).toBe(3);
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  await expect(updated).not.toHaveText(hidden);
  // Refresh shows it is reading, then when it read.
  const shown = (await updated.textContent())!;
  await page.clock.fastForward(2_000);
  await refresh.click();
  await expect(refresh).toBeDisabled();
  await expect(updated).toHaveText("Refreshing…");
  await expect.poll(() => reads.count).toBe(4);
  await expect(refresh).toBeEnabled();
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  await expect(updated).not.toHaveText(shown);
  // A failed refresh keeps the figures, with a toast, and says since when they are.
  const read = (await updated.textContent())!.replace("Updated ", "");
  await fetch(`${MOCK}/fail?request=agents.info&message=${encodeURIComponent("The agent's records are unreadable")}`);
  await refresh.click();
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(dialog.getByRole("alert")).toHaveText("Couldn’t refresh: The agent's records are unreadable");
  await expect(updated).toHaveText(`Not updated since ${read}`);
  await expect(dialog.getByRole("region", { name: "Model" })).toContainText("Opus 5.5");
  expect(reads.count).toBe(5);
  // Its own rereads fail quietly.
  await page.clock.fastForward(10_000);
  await expect.poll(() => reads.count).toBe(6);
  await page.waitForTimeout(600);
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(updated).toHaveText(`Not updated since ${read}`);
  // Closed, it reads no more.
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);
  await page.clock.fastForward(30_000);
  await page.waitForTimeout(300);
  expect(reads.count).toBe(6);
});
