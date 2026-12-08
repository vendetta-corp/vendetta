// The web client against the mock endpoint: pairing, sending, following a turn, tool calls, drafts, questions, and replies.
import { expect } from "@playwright/test";
import { MOCK, online, open, row, inFlight, holdToRecord, sentFrames, test } from "./helpers";

test("pairs with a code and shows the chat list", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Pair with Vendetta" })).toBeVisible();
  await page.getByLabel("Pairing code").fill("mock-mock-mock-mock-mock");
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await expect(row(page, "Master")).toBeVisible();
  await expect(row(page, "Web client parity")).toBeVisible();
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("vendetta.credentials")!).token)).toBe("mock-token");
});

test("refuses a wrong pairing code", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.getByLabel("Pairing code").fill("ABCDE-FGHJK-LMNPQ-RSTUV");
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("not valid");
});

test("asks only for the code on its own endpoint; another server is one press away", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await expect(page.getByLabel("Pairing code")).toBeVisible();
  await expect(page.getByLabel("Server", { exact: true })).toHaveCount(0);
  const origin = new URL(page.url());
  await page.getByRole("button", { name: `Another server… (now ${origin.host})` }).click();
  await expect(page.getByLabel("Server", { exact: true })).toHaveValue("");
});

test("one field takes a whole pairing link, which carries its server", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  const origin = new URL(page.url());
  await page.getByLabel("Pairing code or link").fill(`vendetta://pair?url=ws://${origin.host}/v1&code=mock-mock-mock-mock-mock`);
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await expect(row(page, "Master")).toBeVisible();
});

test("a pairing link opened in the browser pairs at once", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  const origin = new URL(page.url());
  await page.goto(`/?pair=${encodeURIComponent(`vendetta://pair?url=ws://${origin.host}/v1&code=mock-mock-mock-mock-mock`)}`);
  await expect(row(page, "Master")).toBeVisible();
});

test("an entry that is no pairing code says so", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.getByLabel("Pairing code or link").fill("not a code");
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("That isn’t a Vendetta pairing code.");
});

test("orders Master first, attention before running, and badges unread", async ({ page }) => {
  await open(page);
  const titles = await page.locator(".sidebar .row__title").allTextContents();
  expect(titles[0]).toBe("Master");
  expect(titles.indexOf("Release notes")).toBeLessThan(titles.indexOf("Web client parity"));
  await expect(row(page, "Release notes").getByText("Approval required")).toBeVisible();
  await expect(row(page, "Fix the HUD resize").getByText("Question waiting")).toBeVisible();
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
});

test("sends a message, follows the turn, and reads the reply", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Shorter please" });
  await expect(mine).toBeVisible();
  // Delivered, then the agent's receipt once Vendetta accepted it.
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await expect(page.locator(".working__label")).toHaveText("Working");
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." })).toBeVisible();
  await expect(page.locator(".message--agent", { hasText: "Here is my answer" })).toBeVisible({ timeout: 8000 });
  await expect(page.locator(".working")).toHaveCount(0);
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveCount(0);
});

test("a prompt reads Waiting, then Read; one the agent dropped reads Not delivered and resends its text while the chat takes input", async ({ page }) => {
  const frames = sentFrames(page, ["send"]);
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Shorter please" });
  // Once Vendetta accepted it, the agent's receipt takes the place of the delivery checks.
  // The mock reads it 900 ms after Waiting; a loaded host can draw past that, so each state
  // is held through the mock once its own timers ran.
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await fetch(`${MOCK}/receipt?topic=t4&receipt=waiting`);
  await expect(mine.locator(".receipt")).toHaveText("Waiting");
  await expect(mine.locator(".receipt svg")).toHaveCount(1);
  await fetch(`${MOCK}/receipt?topic=t4&receipt=read`);
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await expect(mine.getByLabel("Delivered")).toHaveCount(0);
  await fetch(`${MOCK}/receipt?topic=t4&receipt=dropped`);
  const dropped = mine.locator(".receipt--dropped");
  await expect(dropped).toContainText("Not delivered");
  const error = await page.evaluate(() => {
    const probe = document.body.appendChild(document.createElement("span"));
    probe.style.color = "var(--color-error)";
    const color = getComputedStyle(probe).color;
    probe.remove();
    return color;
  });
  await expect(dropped).toHaveCSS("color", error);
  // A question open takes no prompt: Resend waits for it.
  await fetch(`${MOCK}/ask?topic=t4`);
  await expect(dropped.getByRole("button", { name: "Resend" })).toBeDisabled();
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "Cancel" }).first().click();
  await expect(dropped.getByRole("button", { name: "Resend" })).toBeEnabled();
  await dropped.getByRole("button", { name: "Resend" }).click();
  await expect(page.locator(".message--owner", { hasText: "Shorter please" })).toHaveCount(2);
  await expect(page.locator(".message--owner", { hasText: "Shorter please" }).last().locator(".receipt")).toHaveText("Read");
  expect(frames.filter((f) => f.text === "Shorter please")).toHaveLength(2);
  // A dropped voice note resends what it said, as text.
  await page.goto("/#/topic/t1");
  await holdToRecord(page);
  const note = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(note.locator(".receipt")).toHaveText("Read");
  await fetch(`${MOCK}/receipt?topic=t1&receipt=dropped`);
  await note.getByRole("button", { name: "Resend" }).click();
  await expect(page.locator(".message--owner", { hasText: "This is what the voice note said, transcribed." }).filter({ hasNot: page.locator(".audio") })).toBeVisible();
  expect(frames.at(-1)).toMatchObject({ text: "This is what the voice note said, transcribed.", topic: "t1" });
  expect(frames.at(-1)).not.toHaveProperty("attachments");
});

test("Send now on a prompt waiting mid-turn stops the turn so it goes next", async ({ page }) => {
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t4");
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("Start on the copy");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("main", { name: "Checkout copy" }).locator(".working")).toBeVisible();
  await field.fill("Actually, shorter please");
  await page.keyboard.press("Enter");
  const waiting = page.locator(".message--owner", { hasText: "Actually, shorter please" });
  await expect(waiting.locator(".receipt")).toContainText("Waiting");
  await waiting.getByRole("button", { name: "Send now" }).click();
  await expect(page.locator(".toast")).toHaveText("Stopping the turn: your message goes next.");
  expect(presses.at(-1)).toMatchObject({ data: "n:now", topic: "t4" });
  await expect(waiting.locator(".receipt")).toHaveText("Read");
  await expect(waiting.getByRole("button", { name: "Send now" })).toHaveCount(0);
  await expect(page.locator(".message--agent", { hasText: "Here is my answer to Actually, shorter please" })).toBeVisible();
  await expect(page.locator(".message--agent", { hasText: "Here is my answer to Start on the copy" })).toHaveCount(0);
});

test("an untracked prompt, or one the server stopped knowing, shows only how it arrived", async ({ page }) => {
  // OpenCode reports no receipts.
  await open(page, "#/topic/t5");
  await page.getByLabel("Message", { exact: true }).fill("Crop them square");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Crop them square" });
  await expect(mine.getByLabel("Delivered")).toBeVisible();
  await page.waitForTimeout(1500);
  await expect(mine.locator(".receipt")).toHaveCount(0);
  // An edit without a receipt clears one: unknown is never shown as read.
  await page.goto("/#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Friendlier");
  await page.keyboard.press("Enter");
  const tracked = page.locator(".message--owner", { hasText: "Friendlier" });
  await expect(tracked.locator(".receipt")).toHaveText("Read");
  await fetch(`${MOCK}/receipt?topic=t4&receipt=`);
  await expect(tracked.locator(".receipt")).toHaveCount(0);
  await expect(tracked.locator(".message__meta").getByLabel("Accepted").first()).toBeVisible();
});

test("collapses in-between responses in every chat, still showing work, and outlines final replies", async ({ page }) => {
  await open(page, "#/topic/t4");
  // The turn takes each step after its first only once the test has read the one before.
  await fetch(`${MOCK}/turn-hold`);
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." })).toBeVisible();
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Show in-between responses" }).click();
  const folded = page.locator(".folded").last();
  await expect(folded).toContainText("1 in-between response");
  await expect(folded).toHaveClass(/is-active/);
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." })).toHaveCount(0);
  // Its next step reads a file: a tool call shows with its icon, never its line's mark.
  await fetch(`${MOCK}/turn-hold?go`);
  await expect(folded.locator(".folded__line")).toHaveText("Read(src/ui.rs)");
  await expect(folded.locator(".folded__line [data-kind=read]")).toHaveCount(1);
  await expect(folded).toHaveClass(/is-active/);
  await fetch(`${MOCK}/turn-hold?go`);
  const answer = page.locator(".message--agent", { hasText: "Here is my answer" });
  await expect(answer.locator(".bubble--final")).toBeVisible({ timeout: 8000 });
  await expect(folded).not.toHaveClass(/is-active/);
  await expect(folded.locator(".folded__line")).toHaveCount(0);
  await folded.click();
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." }).locator(".bubble--final")).toHaveCount(0);
  // The choice holds in other chats and after a reload.
  await page.goto("/#/topic/t1");
  await page.reload();
  await online(page);
  const working = page.locator(".folded");
  await expect(working).toHaveClass(/is-active/);
  // The newest of them is the agent's thinking, and shows as thinking.
  await expect(working.locator(".folded__line")).toHaveText("The recorder already keeps the selected row, so the composer only has to pass it through.");
  await expect(working.locator(".folded__line")).toHaveClass(/is-thinking/);
  await expect(page.locator(".message--agent", { hasText: "I read the protocol" }).locator(".bubble--final")).toBeVisible();
});

test("shows the agent's thinking set apart, never to listen to, and hides it from Settings for this browser", async ({ page }) => {
  await open(page, "#/topic/t1");
  const chat = page.getByRole("main", { name: "Web client parity" });
  const thinking = chat.locator(".message--thinking");
  await expect(thinking).toHaveCount(2);
  const first = thinking.first().getByRole("group", { name: "Thinking" });
  await expect(first).toContainText("Thinking");
  await expect(first.locator(".thinking__text")).toHaveCSS("font-style", "italic");
  await expect(first.locator(".thinking__text")).toHaveClass(/is-clamped/);
  // A click on it opens and closes it; no button shows.
  await expect(first.getByRole("button", { name: /Show (more|less)/ })).toHaveCount(0);
  await first.locator(".thinking__text").click();
  await expect(first.locator(".thinking__text")).not.toHaveClass(/is-clamped/);
  await expect(first.getByRole("button", { name: "Thinking" })).toHaveAttribute("aria-expanded", "true");
  await first.locator(".thinking__text").click();
  await expect(first.locator(".thinking__text")).toHaveClass(/is-clamped/);
  await first.getByRole("button", { name: "Thinking" }).press("Enter");
  await expect(first.locator(".thinking__text")).not.toHaveClass(/is-clamped/);
  // Short thinking shows whole.
  await expect(thinking.nth(1).getByRole("button", { name: "Thinking" })).toHaveCount(0);
  // Replies can be listened to; thinking cannot.
  await expect(chat.locator(".message:not(.message--thinking)", { hasText: "Ported the ranking" }).getByRole("button", { name: "Listen" })).toHaveCount(1);
  await expect(thinking.getByRole("button", { name: "Listen" })).toHaveCount(0);
  // The list's preview is what the agent said, not what it thought.
  await expect(row(page, "Web client parity").locator(".row__subtitle")).toHaveText("Ported the ranking. Now wiring the composer.");
  // A history copy of thinking shows too.
  await row(page, "Master").click();
  await expect(page.getByRole("main", { name: "Master" }).locator(".message--thinking")).toContainText("Blocked agents come first");
  // Folded, thinking counts among the in-between responses while it shows.
  await row(page, "Web client parity").click();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Show in-between responses" }).click();
  await expect(chat.locator(".folded")).toContainText("4 in-between responses");

  await page.goto("/#/settings");
  const toggle = page.getByRole("switch", { name: "Show thinking" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await page.goto("/#/topic/t1");
  await expect(chat.locator(".folded")).toContainText("2 in-between responses");
  await expect(chat.locator(".folded__line")).toHaveText("Edit(web/src/ui/Composer.tsx)");
  await chat.locator(".folded").click();
  await expect(chat.locator(".message", { hasText: "to match the chooser" })).toHaveCount(1);
  await expect(chat.locator(".message--thinking")).toHaveCount(0);
  // The choice holds after a reload, and history thinking is hidden too.
  await page.reload();
  await online(page);
  await expect(chat.locator(".folded")).toContainText("2 in-between responses");
  await expect(chat.locator(".message--thinking")).toHaveCount(0);
  await row(page, "Master").click();
  const master = page.getByRole("main", { name: "Master" });
  await expect(master.locator(".message--agent", { hasText: "Three things" })).toBeVisible();
  await expect(master.locator(".message--thinking")).toHaveCount(0);
  await expect(master.locator(".folded")).toHaveCount(0);
  await page.goto("/#/settings");
  await expect(page.getByRole("switch", { name: "Show thinking" })).toHaveAttribute("aria-checked", "false");
});

test("shows in-between responses until Settings hides them, folded into one row", async ({ page }) => {
  await open(page, "#/settings");
  const toggle = page.getByRole("switch", { name: "Show in-between responses" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await page.goto("/#/topic/t1");
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(chat.locator(".message", { hasText: "Ported the ranking" })).toBeVisible();
  await expect(chat.locator(".folded")).toHaveCount(0);
  await page.goto("/#/settings");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await page.goto("/#/topic/t1");
  await expect(chat.locator(".folded")).toContainText("4 in-between responses");
  // The same choice as the chat menu's folding: it holds after a reload.
  await page.reload();
  await online(page);
  await expect(chat.locator(".folded")).toContainText("4 in-between responses");
  await page.goto("/#/settings");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
});

test("shows the agent's tool calls between its responses, and hides them from Settings for this browser", async ({ page }) => {
  await open(page, "#/topic/t1");
  const chat = page.getByRole("main", { name: "Web client parity" });
  const said = chat.locator(".message", { hasText: "Ported the ranking" });
  const calls = said.locator(".tool-line");
  await expect(calls).toHaveCount(2);
  await expect(calls.nth(0).locator(".tool-line__name")).toHaveText("Bash");
  await expect(calls.nth(1).locator(".tool-line__detail")).toHaveText("(web/src/ui/Composer.tsx)");
  // Each with its tool's icon; the line's mark never shows, here or in the list.
  await expect(calls.nth(0).locator("[data-kind=terminal]")).toHaveCount(1);
  await expect(calls.nth(1).locator("[data-kind=edit]")).toHaveCount(1);
  expect(await page.locator("body").innerText()).not.toContain("\u23FA");

  await page.goto("/#/settings");
  const toggle = page.getByRole("switch", { name: "Show tool calls" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  // The live tool call has no setting: it never shows above the composer.
  await expect(page.getByRole("switch", { name: "Show live tool" })).toHaveCount(0);
  await page.goto("/#/topic/t1");
  await expect(said).toContainText("Now wiring the composer.");
  await expect(chat.locator(".message .tool-line")).toHaveCount(0);
  // A response that was only tool calls is gone, and folding counts what shows.
  await page.goto("/#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const t4 = page.getByRole("main");
  await expect(t4.locator(".message--agent", { hasText: "Looking at that now." })).toBeVisible();
  await expect(t4.locator(".message .tool-line")).toHaveCount(0);
  // The choice holds after a reload.
  await page.goto("/#/topic/t1");
  await page.reload();
  await online(page);
  await expect(said).toContainText("Now wiring the composer.");
  await expect(chat.locator(".message .tool-line")).toHaveCount(0);
});

test("shows tool calls in flight only in the overview card, never above the composer", async ({ page }) => {
  await open(page, "#/topic/t1");
  const needle = "tool-needle-7f3a";
  await inFlight("t1", [{ name: "Grep", detail: needle }]);
  const chat = page.getByRole("main", { name: "Web client parity" });
  // The working line says the agent works, without the call.
  await expect(chat.locator(".working__label")).toHaveText("Working");
  await expect(chat.locator(".working")).not.toContainText(needle);
  await expect(chat.locator(".working .tool-line")).toHaveCount(0);
  // Not in the chat list, the messages, or the details beside them.
  await expect(page.locator(".sidebar")).not.toContainText(needle);
  await expect(chat.locator(".chat__scroll")).not.toContainText(needle);
  await expect(page.locator(".inspector")).toBeVisible();
  await expect(page.locator(".inspector")).not.toContainText(needle);
  // Searching never finds one, in titles or messages.
  await page.getByLabel("Search chats").click();
  const found = page.getByRole("dialog", { name: "Search" });
  await found.getByRole("combobox").fill(needle);
  await found.getByRole("radio", { name: "All" }).click();
  await expect(found.getByRole("listbox")).toHaveAttribute("aria-busy", "false");
  await expect(found.getByRole("option")).toHaveCount(0);
  await expect(found).toContainText("Nothing matches.");
  await page.keyboard.press("Escape");
  await expect(row(page, "Web client parity")).toBeVisible();
  // Nor does another chat, the overview, or history.
  await row(page, "Checkout copy").click();
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await expect(page.locator(".working")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(needle);
  // The overview's card shows it as that agent's line, as its chat does, and nowhere else.
  await page.goto("/#/");
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.getByRole("group", { name: "Web client parity", exact: true }).locator(".dash-card__line.is-mono")).toContainText(needle);
  await expect(page.locator(".sidebar")).not.toContainText(needle);
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".sidebar")).toContainText("Web client parity");
  await expect(page.locator(".sidebar")).not.toContainText(needle);
});

test("keeps a draft per chat across navigation and reloads", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("half a thought");
  await row(page, "Product photos").click();
  await expect(row(page, "Checkout copy")).toContainText("Draft:");
  await page.reload();
  await online(page);
  await row(page, "Checkout copy").click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("half a thought");
});

test("answers a question card with the router's own button", async ({ page }) => {
  await open(page, "#/topic/t2");
  const card = page.locator(".question");
  await expect(card.getByText("Where should the HUD anchor?")).toBeVisible();
  await expect(card.getByText("recommended")).toBeVisible();
  await card.getByRole("radio", { name: /Top right/ }).click();
  await expect(page.locator(".toast")).toHaveText("Answer submitted.");
  await expect(card).toHaveCount(0);
  // The answer's card stands for the menu, and opens to what it asked.
  await expect(page.getByRole("region", { name: "Question answered", exact: true })).toHaveCount(0);
  const answered = page.getByRole("region", { name: "Answered", exact: true });
  await expect(answered.locator(".answered__choice")).toHaveText("Top right");
  await answered.getByRole("button", { name: "Show what was asked" }).click();
  await expect(answered.locator(".asked__prompt")).toContainText("Where should the HUD anchor?");
  await answered.getByRole("button", { name: "Hide what was asked" }).click();
  await expect(answered.locator(".asked__page")).toHaveCount(0);
  await expect(page.locator(".message--agent", { hasText: "anchoring it top right" })).toBeVisible();
});

test("answers a two-question menu, then shows the answer as one card that holds what was asked, never as text", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/ask?topic=t4`);
  const live = page.locator(".question");
  await expect(live.last().getByText("Where should the release go first?")).toBeVisible();
  await expect(live.last().locator(".question__step")).toHaveText("1 of 2");
  await live.last().getByRole("radio", { name: /Staging/ }).click();
  await expect(live.last().getByText("When did the checkout regression start?")).toBeVisible();
  // Other / custom puts the composer in reply to the card, focused; no prompt message comes.
  await live.last().getByRole("button", { name: "Other / custom" }).click();
  const answer = page.getByLabel("Your answer", { exact: true });
  await expect(answer).toBeFocused();
  await expect(page.locator(".composer__reply")).toContainText("Regression");
  await page.keyboard.type("Yesterday");
  await page.keyboard.press("Enter");
  await expect(live.last().getByText("Review answers")).toBeVisible();
  await live.last().getByRole("button", { name: "Submit" }).click();
  await expect(page.locator(".toast")).toHaveText("Answer submitted.");
  await expect(live).toHaveCount(0);

  // Every page, the prompt, and the reply fold into the answer's card.
  await expect(page.getByRole("region", { name: "Question answered", exact: true })).toHaveCount(0);
  await expect(page.locator(".message--agent", { hasText: "Reply to this message" })).toHaveCount(0);
  await expect(page.locator(".message--owner", { hasText: "Yesterday" })).toHaveCount(0);

  const answered = page.getByRole("region", { name: "Answered", exact: true });
  const items = answered.locator(".answered__item");
  await expect(items).toHaveCount(2);
  await expect(items.nth(0).locator(".answered__header")).toHaveText("Target");
  await expect(items.nth(0).locator(".answered__question")).toHaveText("Where should the release go first?");
  await expect(items.nth(0).locator(".answered__choice")).toHaveText("Staging");
  await expect(items.nth(1).getByLabel("Custom answer")).toHaveText("Yesterday");
  // Never the plain text of the pages or the receipt.
  const chat = page.getByRole("main", { name: "Checkout copy" });
  for (const text of ["Question answered.", "Review answers", "Custom answer:", "Choose one option.", "Question 1 of 2"]) await expect(chat.getByText(text, { exact: false })).toHaveCount(0);
  await expect(page.locator(".message--agent", { hasText: "bisect from yesterday" })).toBeVisible();

  // Opened, it shows each question as last asked, with its options.
  const toggle = answered.getByRole("button", { name: "Show what was asked" });
  await toggle.click();
  await expect(answered.locator(".answered__toggle")).toHaveAttribute("aria-expanded", "true");
  await expect(answered.locator(".asked__page")).toHaveCount(2);
  await expect(answered.locator(".asked__page").nth(0)).toContainText("1 of 2");
  await expect(answered.locator(".asked__page").nth(0).locator(".asked__options li")).toHaveCount(3);
  await expect(answered.getByRole("radio")).toHaveCount(0);
  await expect(answered.getByRole("button")).toHaveCount(1);

  // After a reload the menus come back resolved, as the server keeps them, folded again.
  await page.reload();
  await online(page);
  await expect(page.getByRole("region", { name: "Answered", exact: true }).getByRole("button", { name: "Show what was asked" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Question answered", exact: true })).toHaveCount(0);
  await expect(page.locator(".question")).toHaveCount(0);
});

test("a reply to a question card is its custom answer, without pressing Other / custom", async ({ page }) => {
  await open(page, "#/topic/t2");
  const card = page.locator(".question");
  await expect(card.getByText("Where should the HUD anchor?")).toBeVisible();
  const message = page.locator(".message--agent", { has: card });
  await message.hover();
  await message.getByRole("button", { name: "Reply", exact: true }).click();
  await page.getByLabel("Your answer", { exact: true }).fill("Bottom centre");
  await page.keyboard.press("Enter");
  await expect(card).toHaveCount(0);
  const answered = page.getByRole("region", { name: "Answered", exact: true });
  await expect(answered.getByLabel("Custom answer")).toHaveText("Bottom centre");
  await expect(page.locator(".message--agent", { hasText: "Reply to this message" })).toHaveCount(0);
});

test("a message sent while a question is open waits for it, beside one card, and goes once it is answered", async ({ page }) => {
  await open(page, "#/topic/t2");
  const card = page.locator(".question");
  await expect(card.getByText("Where should the HUD anchor?")).toBeVisible();
  await page.getByLabel("Message", { exact: true }).fill("i had to reload the page");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "i had to reload the page" });
  await expect(mine.locator(".receipt")).toHaveText("Waiting");
  await expect(mine.getByText("Not delivered")).toHaveCount(0);
  await expect(mine.locator(".refused, .failed-mark")).toHaveCount(0);
  await expect(card).toHaveCount(1);
  await card.getByRole("radio", { name: /Top right/ }).click();
  await expect(page.locator(".toast")).toHaveText("Answer submitted.");
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await expect(page.locator(".question")).toHaveCount(0);
});

test("cancels a question: one cancelled card that holds what was asked, without the text", async ({ page }) => {
  await open(page, "#/topic/t2");
  await page.locator(".question").getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator(".toast")).toHaveText("Question cancelled.");
  await expect(page.locator(".question")).toHaveCount(0);
  const card = page.getByRole("region", { name: "Question cancelled", exact: true });
  await expect(card).toHaveCount(1);
  await expect(card).toHaveClass(/is-cancelled/);
  await expect(card.locator(".answered__label")).toHaveText("Question cancelled");
  await expect(card.locator(".answered__asked")).toHaveText("Where should the HUD anchor?");
  await expect(card.locator(".answered__answer")).toHaveCount(0);
  await card.getByRole("button", { name: "Show what was asked" }).click();
  await expect(card.locator(".asked__page")).toHaveCount(1);
  await expect(page.getByRole("main", { name: "Fix the HUD resize" }).getByText("Question cancelled.", { exact: true })).toHaveCount(0);
});

test("replies to a message and quotes it", async ({ page }) => {
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Reply" }).click();
  await expect(page.locator(".composer__reply")).toContainText("Almost yours");
  await page.getByLabel("Message", { exact: true }).fill("Why that wording?");
  await page.keyboard.press("Enter");
  await expect(page.locator(".message--owner .reply-quote", { hasText: "Almost yours" })).toBeVisible();
});

test("collapses a long message and remembers it", async ({ page }) => {
  await open(page, "#/topic/t4");
  const long = page.locator(".message--agent", { hasText: "Copy audit" });
  await long.getByRole("button", { name: "Show less" }).click();
  await expect(long.getByText("Paragraph 30")).toHaveCount(0);
  await page.reload();
  await online(page);
  await expect(page.locator(".message--agent", { hasText: "Copy audit" }).getByRole("button", { name: "Show more" })).toBeVisible();
});
