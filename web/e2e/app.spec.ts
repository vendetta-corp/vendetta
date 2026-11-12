// The web client against the mock endpoint: every feature the iOS app offers.
import { readFileSync } from "node:fs";
import { inflateRawSync } from "node:zlib";
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** Opens the app on fresh fixtures; `delays` holds the mock's replies to those requests, as "<type>.<action>" or "launch". */
async function open(page: Page, route = "#/", prefs: Record<string, string> = {}, delays: Record<string, number> = {}) {
  await fetch(`${MOCK}/reset`);
  for (const [request, ms] of Object.entries(delays)) await fetch(`${MOCK}/delay?request=${request}&ms=${ms}`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`muxscope.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  // A fresh load fetches every module from the dev server and connects: give it time on a busy machine.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
}

const row = (page: Page, title: string) => page.locator(".sidebar .row", { hasText: title });

/** An agent's window on the canvas, by its title. */
const canvasWindow = (page: Page, title: string) => page.getByRole("main", { name: "Overview" }).getByRole("group", { name: title, exact: true });
/** The canvas with its windows showing their terminals instead of their chats. */
const terminalView = { canvasMode: JSON.stringify("terminal") };

/** The running agent's tool calls in flight, as the server's next topic event lists them. */
async function inFlight(topic: string, tools: { name: string; detail?: string; done?: boolean }[]) {
  const response = await fetch(`${MOCK}/tools?topic=${topic}&tools=${encodeURIComponent(JSON.stringify(tools))}`);
  expect(response.ok).toBe(true);
}

test("pairs with a code and shows the chat list", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "muxscope" })).toBeVisible();
  await page.getByLabel("Pairing code").fill("mock-mock-mock-mock-mock");
  await page.getByRole("button", { name: "Pair", exact: true }).last().click();
  await expect(row(page, "Master")).toBeVisible();
  await expect(row(page, "Web client parity")).toBeVisible();
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("muxscope.credentials")!).token)).toBe("mock-token");
});

test("refuses a wrong pairing code", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.getByLabel("Pairing code").fill("ABCDE-FGHJK-LMNPQ-RSTUV");
  await page.getByRole("button", { name: "Pair", exact: true }).last().click();
  await expect(page.getByRole("alert")).toContainText("not valid");
});

test("asks only for the code on its own endpoint; another server is one press away", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await expect(page.getByLabel("Pairing code")).toBeVisible();
  await expect(page.getByLabel("Server", { exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Another server…" }).click();
  const origin = new URL(page.url());
  await expect(page.getByLabel("Server", { exact: true })).toHaveValue(`ws://${origin.host}/v1`);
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
  // Delivered, then the agent's receipt once Muxscope accepted it.
  await expect(mine.locator(".receipt")).toHaveText("Read");
  await expect(page.locator(".working__label")).toHaveText("Working");
  await expect(page.locator(".working__step")).toBeVisible();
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
  // Once Muxscope accepted it, the agent's receipt takes the place of the delivery checks.
  await expect(mine.locator(".receipt")).toHaveText("Waiting");
  await expect(mine.locator(".receipt svg")).toHaveCount(1);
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
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." })).toBeVisible();
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Collapse in-between responses" }).click();
  const folded = page.locator(".folded").last();
  await expect(folded).toContainText("1 in-between response");
  await expect(folded).toHaveClass(/is-active/);
  await expect(folded.locator(".folded__line")).toHaveText("⏺ Read(src/ui.rs)");
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." })).toHaveCount(0);
  const answer = page.locator(".message--agent", { hasText: "Here is my answer" });
  await expect(answer.locator(".bubble--final")).toBeVisible({ timeout: 8000 });
  await expect(folded).not.toHaveClass(/is-active/);
  await expect(folded.locator(".folded__line")).toHaveCount(0);
  await folded.click();
  await expect(page.locator(".message--agent", { hasText: "Looking at that now." }).locator(".bubble--final")).toHaveCount(0);
  // The choice holds in other chats and after a reload.
  await page.goto("/#/topic/t1");
  await page.reload();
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
  await page.getByRole("menuitem", { name: "Collapse in-between responses" }).click();
  await expect(chat.locator(".folded")).toContainText("4 in-between responses");

  await page.goto("/#/settings");
  const toggle = page.getByRole("switch", { name: "Show thinking" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await page.goto("/#/topic/t1");
  await expect(chat.locator(".folded")).toContainText("2 in-between responses");
  await expect(chat.locator(".folded__line")).toHaveText("⏺ Edit(web/src/ui/Composer.tsx)");
  await chat.locator(".folded").click();
  await expect(chat.locator(".message", { hasText: "to match the chooser" })).toHaveCount(1);
  await expect(chat.locator(".message--thinking")).toHaveCount(0);
  // The choice holds after a reload, and history thinking is hidden too.
  await page.reload();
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

test("shows the running agent's current tool call in its working line as calls start and finish", async ({ page }) => {
  await open(page, "#/topic/t1");
  const chat = page.getByRole("main", { name: "Web client parity" });
  const working = chat.locator(".working");
  const tool = working.locator(".working__tool");
  const scroller = chat.locator(".chat__scroll");
  await expect(tool.locator(".tool-line__name")).toHaveText("Bash");
  await expect(tool.locator(".tool-line__detail")).toHaveText("(bun run e2e --grep 'working line')");
  await expect(tool.locator(".tool-line__more")).toHaveCount(0);
  // Beside the plan's progress, not in place of it.
  await expect(working.locator(".working__label")).toHaveText("Working");
  await expect(working.locator(".working__step")).toHaveText("Composer and voice notes");
  await page.waitForTimeout(1000);
  const height = (await working.boundingBox())!.height;
  const atEnd = () => scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  expect(await atEnd()).toBeLessThan(2);

  // A second call starts: the newest shows, with how many more are in flight.
  await inFlight("t1", [{ name: "Bash", detail: "bun run e2e --grep 'working line'" }, { name: "Read", detail: "src/ui.rs" }]);
  await expect(tool.locator(".tool-line__name")).toHaveText("Read");
  await expect(tool.locator(".tool-line__detail")).toHaveText("(src/ui.rs)");
  await expect(tool.locator(".tool-line__more")).toHaveText("+1 more");
  await expect(tool).toHaveAttribute("title", "Bash(bun run e2e --grep 'working line')\nRead(src/ui.rs)");
  // The older one finishes; a call without a detail shows its name alone.
  await inFlight("t1", [{ name: "Read", detail: "src/ui.rs" }, { name: "TodoWrite" }]);
  await expect(tool.locator(".tool-line__name")).toHaveText("TodoWrite");
  await expect(tool.locator(".tool-line__detail")).toHaveCount(0);
  // However long, it stays one line, so the chat above never moves.
  await inFlight("t1", [{ name: "Bash", detail: "cargo test --workspace --locked -- --nocapture ".repeat(8).trim() }]);
  await expect(tool.locator(".tool-line__name")).toHaveText("Bash");
  await expect(tool.locator(".tool-line__detail")).toHaveCSS("text-overflow", "ellipsis");
  expect((await working.boundingBox())!.height).toBe(height);
  expect(await atEnd()).toBeLessThan(2);
  // Nothing in flight: the line reads as before.
  await inFlight("t1", []);
  await expect(tool).toHaveCount(0);
  await expect(working.locator(".working__toggle")).not.toHaveClass(/has-tool/);
  await expect(working.locator(".working__step")).toHaveText("Composer and voice notes");
  expect((await working.boundingBox())!.height).toBe(height);
  expect(await atEnd()).toBeLessThan(2);

  // On a phone the call takes the line, beside the dots, and the height holds as calls come and go.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(working.locator(".working__step")).toBeVisible();
  const narrow = (await working.boundingBox())!.height;
  await inFlight("t1", [{ name: "Edit", detail: "web/src/ui/Bars.tsx" }, { name: "Bash", detail: "bun run check && bun run test && bun run e2e" }]);
  await expect(tool.locator(".tool-line__name")).toHaveText("Bash");
  await expect(working.locator(".dots")).toBeVisible();
  for (const part of [".working__label", ".working__count", ".working__step"]) await expect(working.locator(part)).toBeHidden();
  expect((await working.boundingBox())!.height).toBe(narrow);
  const line = (await working.locator(".working__line").boundingBox())!;
  const shown = (await tool.boundingBox())!;
  expect(shown.x + shown.width).toBeLessThanOrEqual(line.x + line.width);
  await inFlight("t1", []);
  await expect(tool).toHaveCount(0);
  for (const part of [".working__label", ".working__count", ".working__step"]) await expect(working.locator(part)).toBeVisible();
  expect((await working.boundingBox())!.height).toBe(narrow);
  expect(await atEnd()).toBeLessThan(2);
});

test("dims the turn's last tool call while none is open, without a count", async ({ page }) => {
  await open(page, "#/topic/t1");
  const working = page.getByRole("main", { name: "Web client parity" }).locator(".working");
  const tool = working.locator(".working__tool");
  const name = tool.locator(".tool-line__name");
  const detail = tool.locator(".tool-line__detail");
  // In flight, it reads as doing now.
  await expect(name).toHaveText("Bash");
  await expect(tool).not.toHaveClass(/is-done/);
  await expect(name).toHaveCSS("font-weight", "600");
  const muted = await detail.evaluate((el) => getComputedStyle(el).color);
  expect(await name.evaluate((el) => getComputedStyle(el).color)).not.toBe(muted);
  // Finished with none open, it stays, dimmed, as the last thing the agent did.
  await inFlight("t1", [{ name: "Read", detail: "src/app.ts", done: true }]);
  await expect(name).toHaveText("Read");
  await expect(detail).toHaveText(/^\(src\/app\.ts\)/);
  await expect(tool).toHaveClass(/is-done/);
  await expect(name).toHaveCSS("color", muted);
  await expect(name).toHaveCSS("font-weight", "400");
  await expect(tool.locator(".tool-line__dot")).toHaveCSS("color", muted);
  await expect(tool.locator(".tool-line__more")).toHaveCount(0);
  await expect(working.locator(".working__label")).toHaveText("Working");
  // The next call starts, in flight again.
  await inFlight("t1", [{ name: "Edit", detail: "src/app.ts" }]);
  await expect(name).toHaveText("Edit");
  await expect(tool).not.toHaveClass(/is-done/);
  await expect(name).toHaveCSS("font-weight", "600");
});

test("hides the current tool call from Settings for this browser", async ({ page }) => {
  await open(page, "#/settings");
  const toggle = page.getByRole("switch", { name: "Show current tools" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await page.goto("/#/topic/t1");
  const working = page.getByRole("main", { name: "Web client parity" }).locator(".working");
  await expect(working.locator(".working__step")).toHaveText("Composer and voice notes");
  await expect(working.locator(".working__tool")).toHaveCount(0);
  await expect(working.locator(".working__toggle")).not.toHaveClass(/has-tool/);
  // Calls that start meanwhile stay hidden, and the choice holds after a reload.
  await inFlight("t1", [{ name: "Read", detail: "src/ui.rs" }]);
  await page.reload();
  await expect(working.locator(".working__step")).toHaveText("Composer and voice notes");
  await expect(working.locator(".working__tool")).toHaveCount(0);
  // Turned back on, the call in flight shows at once.
  await page.goto("/#/settings");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await page.goto("/#/topic/t1");
  await expect(working.locator(".working__tool .tool-line__name")).toHaveText("Read");
});

test("shows tool calls in flight only in the open chat's working line and its canvas window", async ({ page }) => {
  await open(page, "#/topic/t1");
  const needle = "tool-needle-7f3a";
  await inFlight("t1", [{ name: "Grep", detail: needle }]);
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(chat.locator(".working__tool")).toContainText(needle);
  // Not in the chat list, the messages, or the details beside them.
  await expect(page.locator(".sidebar")).not.toContainText(needle);
  await expect(chat.locator(".chat__scroll")).not.toContainText(needle);
  await expect(page.locator(".inspector")).toBeVisible();
  await expect(page.locator(".inspector")).not.toContainText(needle);
  // Searching never finds one, in titles or messages.
  const search = page.getByLabel("Search chats");
  await search.fill(needle);
  await page.getByRole("radio", { name: "All" }).click();
  await expect(page.locator(".sidebar .list")).toHaveAttribute("aria-busy", "false");
  await expect(row(page, "Web client parity")).toHaveCount(0);
  await expect(page.locator(".hit")).toHaveCount(0);
  await search.fill("");
  await expect(row(page, "Web client parity")).toBeVisible();
  // Nor does another chat, the overview, or history.
  await row(page, "Checkout copy").click();
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await expect(page.locator(".working")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(needle);
  // The overview's canvas shows it in that agent's window, as its chat does, and nowhere else.
  await page.goto("/#/");
  await expect(canvasWindow(page, "Web client parity").locator(".working__tool")).toContainText(needle);
  await expect(page.locator(".canvas__panel")).not.toContainText(needle);
  await expect(page.locator(".sidebar")).not.toContainText(needle);
  await page.getByRole("radio", { name: "Terminal" }).click();
  await expect(canvasWindow(page, "Web client parity").getByLabel("Terminal screen")).toBeVisible();
  await expect(page.locator("body")).not.toContainText(needle);
  await page.getByRole("radio", { name: "History" }).click();
  await expect(page.locator(".sidebar")).toContainText("Web client parity");
  await expect(page.locator("body")).not.toContainText(needle);
});

test("keeps a draft per chat across navigation and reloads", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("half a thought");
  await row(page, "Product photos").click();
  await expect(row(page, "Checkout copy")).toContainText("Draft:");
  await page.reload();
  await row(page, "Checkout copy").click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveValue("half a thought");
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
  // A typed answer, in reply to the router's prompt.
  await live.last().getByRole("button", { name: "Other / custom" }).click();
  await page.locator(".message--agent", { hasText: "Reply to this message with your custom answer" }).locator(".reply-prompt").click();
  await page.getByLabel("Your answer", { exact: true }).fill("Yesterday");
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
  await expect(page.getByRole("region", { name: "Answered", exact: true }).getByRole("button", { name: "Show what was asked" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Question answered", exact: true })).toHaveCount(0);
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
  await expect(page.locator(".message--agent", { hasText: "Copy audit" }).getByRole("button", { name: "Show more" })).toBeVisible();
});

test("plays a voice note and shows its transcription", async ({ page }) => {
  await open(page, "#/topic/t4");
  const note = page.locator(".message--owner .audio");
  await expect(page.locator(".transcript")).toContainText("shorter and friendlier");
  await note.getByRole("button", { name: "Play" }).click();
  await expect(note.getByRole("button", { name: "Pause" })).toBeVisible();
});

test("records a voice note by holding, and gets its transcription", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  await expect(page.locator(".lock-hint")).toBeVisible();
  await page.waitForTimeout(1200);
  await page.mouse.up();
  const sent = page.locator(".message--owner .audio");
  await expect(sent).toBeVisible();
  await expect(page.locator(".message--owner .transcript")).toContainText("transcribed");
});

test("sends a voice note to a chat from the list without opening it", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("status", { name: "Recording" })).toBeVisible();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(dialog).toHaveCount(0);
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await page.waitForTimeout(1200);
  await dialog.getByRole("button", { name: "Send" }).click();
  await expect(page.getByText("Voice note sent to Checkout copy")).toBeVisible();
  expect(page.url()).not.toContain("#/topic/");
  await row(page, "Checkout copy").click();
  const sent = page.locator(".message--owner").last();
  await expect(sent.locator(".audio")).toBeVisible();
  await expect(sent.locator(".transcript")).toContainText("transcribed");
});

test("locks a recording by sliding up, then sends it", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.waitForTimeout(400);
  await page.mouse.move(x, y - 40, { steps: 5 });
  await page.mouse.move(x, y - 90, { steps: 5 });
  await page.mouse.up();
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await page.waitForTimeout(800);
  await page.getByRole("button", { name: "Send voice message" }).click();
  await expect(page.locator(".message--owner .audio")).toBeVisible();
});

test("a tap on the microphone explains how to record", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.getByRole("button", { name: "Record a voice message" }).click();
  await expect(page.locator(".toast")).toHaveText("Hold to record. Slide up to lock.");
});

/** Holds the microphone long enough for a voice note, then lets go. */
async function holdToRecord(page: Page, ms = 1200) {
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  await page.waitForTimeout(ms);
  await page.mouse.up();
}

test("a voice note Muxscope refuses waits in the chat, across a reload, until Retry sends it", async ({ page }) => {
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/fail?request=send&message=${encodeURIComponent("Voice notes must be at most 5 minutes")}`);
  await holdToRecord(page);
  const failed = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(failed.locator(".failed-mark")).toContainText("Voice notes must be at most 5 minutes");
  await fetch(`${MOCK}/fail?request=send&clear`);
  // The page closing loses nothing: the note and its audio are still here to send.
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(failed).toHaveCount(1);
  await expect(failed.locator(".audio")).toBeVisible();
  await failed.locator(".failed-mark").click();
  await expect(failed.locator(".transcript")).toContainText("transcribed");
  await expect(failed).toHaveCount(1);
  await expect(page.locator(".failed-mark")).toHaveCount(0);
});

test("a voice note whose connection drops before Muxscope confirms it reads unconfirmed, and Retry sends it once", async ({ page }) => {
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/drop?request=send`);
  await holdToRecord(page);
  const note = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  // The next connection's missed events do not have it, so it never arrived.
  await expect(note.locator(".failed-mark")).toContainText("Not confirmed", { timeout: 15_000 });
  await note.locator(".audio").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Discard" })).toBeVisible();
  await page.keyboard.press("Escape");
  // Muxscope may have it: the mark asks first.
  await note.locator(".failed-mark").click();
  await page.getByRole("dialog", { name: "Send this again?" }).getByRole("button", { name: "Send Again" }).click();
  await expect(note.locator(".transcript")).toContainText("transcribed");
  await expect(note).toHaveCount(1);
});

// MARK: The voice limit

/** Voice notes the mock has received: their format and a hash of their audio. */
const voicesSent = async (): Promise<{ mime: string; size: number; head: string; hash: string; duration?: number }[]> => (await fetch(`${MOCK}/voices`)).json();
/** Opens the app with the server saying these about voice, as `voice_max_seconds` and `transcription`. */
async function openSaying(page: Page, route: string, features: { voice_max_seconds?: number; transcription?: boolean }) {
  await open(page, route);
  const query = Object.entries(features).map(([k, v]) => `${k}=${v}`).join("&");
  await fetch(`${MOCK}/features?${query}`);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
}

test("shows the time left in a recording's last minute, and sends it when the limit is reached", async ({ page }) => {
  // A tiny limit from Muxscope, so the test reaches it in seconds.
  await openSaying(page, "#/topic/t5", { voice_max_seconds: 8 });
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  // From the keyboard it records hands-free, until the limit.
  await page.keyboard.press("Enter");
  const bar = page.getByRole("status", { name: "Recording" });
  const left = bar.getByRole("timer");
  await expect(left).toHaveText(/^0:0[5-8] left$/);
  await expect(left).toHaveAccessibleName(/^\d seconds? left$/);
  await expect(left).toHaveText(/^0:0[0-3] left$/, { timeout: 8000 });
  // At the limit it stops and sends what was said.
  await expect(bar).toHaveCount(0, { timeout: 5000 });
  const sent = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(sent.locator(".transcript")).toContainText("transcribed");
  const [voice] = await voicesSent();
  // Compressed by default: WebM's EBML header, far under WAV's 32 KB a second.
  expect(voice).toMatchObject({ mime: "audio/webm", head: "1a45dfa3" });
  expect(voice.duration).toBeGreaterThanOrEqual(7);
  expect(voice.duration).toBeLessThanOrEqual(9);
  expect(voice.size).toBeGreaterThan(0);
  expect(voice.size).toBeLessThan(9 * 16_000);
});

test("a voice note from the list stops and sends at the limit, with the time left before it", async ({ page }) => {
  await openSaying(page, "#/", { voice_max_seconds: 8 });
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("timer")).toBeVisible();
  await expect(page.getByText("Voice note sent to Checkout copy")).toBeVisible({ timeout: 12_000 });
  await expect(dialog).toHaveCount(0);
  // The toast shows as the note is staged; the upload follows the checked send.
  await expect.poll(async () => (await voicesSent()).length).toBe(1);
});

test("no time left shows until the last minute of the limit", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await page.waitForTimeout(600);
  await expect(page.getByRole("status", { name: "Recording" }).getByRole("timer")).toHaveCount(0);
  await page.getByRole("button", { name: "Delete recording" }).click();
});

test("keeps the voice limit Muxscope last said in this browser", async ({ page }) => {
  await open(page, "#/topic/t5");
  const saved = () => page.evaluate(() => localStorage.getItem("muxscope.voiceMaxSeconds"));
  await expect.poll(saved).toBe("900");
  await fetch(`${MOCK}/features?voice_max_seconds=120`);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect.poll(saved).toBe("120");
  // Two minutes: the time left shows from the start of the last one.
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await expect(page.getByRole("status", { name: "Recording" }).getByRole("timer")).toHaveCount(0);
  await page.getByRole("button", { name: "Delete recording" }).click();
});

test("offers no voice while Muxscope has no transcription", async ({ page }) => {
  await openSaying(page, "#/topic/t5", { transcription: false });
  await expect(page.getByRole("button", { name: "Record a voice message" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Talk to Master" })).toHaveCount(0);
  const chat = page.getByRole("main", { name: "Product photos" });
  await expect(chat.getByRole("button", { name: "Voice mode" })).toHaveCount(0);
  await expect(chat.locator(".modes").getByRole("button", { name: /Voice/ })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Voice note to / })).toHaveCount(0);
  await row(page, "Checkout copy").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Send voice note" })).toHaveCount(0);
  await expect(page.getByRole("menuitem", { name: "Voice mode" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // Alt+M says why instead.
  await page.keyboard.press("Alt+m");
  await expect(page.locator(".toast")).toHaveText("Voice is off: Muxscope has no transcription set up.");
  // Typing still sends.
  await page.getByLabel("Message", { exact: true }).fill("Typed instead");
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeEnabled();
  await page.getByLabel("Message", { exact: true }).fill("");
  // Once it has transcription again, voice is back.
  await fetch(`${MOCK}/features?transcription=true`);
  await page.reload();
  await expect(page.getByRole("button", { name: "Record a voice message" })).toBeVisible();
});

test("records WAV where this browser asks for it, the fallback where nothing compressed records", async ({ page }) => {
  await open(page, "#/topic/t5", { voiceFormat: JSON.stringify("wav") });
  await holdToRecord(page, 1500);
  const sent = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(sent.locator(".transcript")).toContainText("transcribed");
  const [voice] = await voicesSent();
  // 16 kHz 16-bit mono: about 32 KB a second.
  expect(voice).toMatchObject({ mime: "audio/wav", head: "52494646" });
  expect(voice.size).toBeGreaterThan(1.2 * 30_000);
  expect(voice.size).toBeLessThan(2.5 * 34_000);
});

test("a voice note Muxscope rejects keeps its audio in this browser, and Retry after a reload sends the same audio", async ({ page }) => {
  await open(page, "#/topic/t5");
  await fetch(`${MOCK}/fail?request=voice&message=transcription`);
  await holdToRecord(page);
  const notes = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(notes.first().locator(".failed-mark")).toBeVisible();
  await fetch(`${MOCK}/fail?request=voice&clear`);
  // Kept until Muxscope accepts it, across a reload.
  const kept = () => page.evaluate(async () => {
    const open = indexedDB.open("muxscope-state");
    const db: IDBDatabase = await new Promise((resolve) => (open.onsuccess = () => resolve(open.result)));
    const read = db.transaction("kv").objectStore("kv").get("keptVoice");
    return new Promise<{ blobs: string[] }[]>((resolve) => (read.onsuccess = () => resolve(read.result ?? [])));
  });
  await expect.poll(async () => (await kept()).length).toBe(1);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await notes.first().locator(".failed-mark").click();
  await expect(notes).toHaveCount(2);
  await expect(notes.last().locator(".transcript")).toContainText("transcribed");
  const [first, again] = await voicesSent();
  expect(again.hash).toBe(first.hash);
  // The resend was accepted; the rejected one stays kept for another try.
  await expect.poll(async () => (await kept()).length).toBe(1);
});

test("leaving a chat while recording keeps the voice note there unsent", async ({ page }) => {
  await open(page, "#/topic/t5");
  const mic = page.getByRole("button", { name: "Record a voice message" });
  await mic.focus();
  // From the keyboard it records hands-free.
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Delete recording" })).toBeVisible();
  await page.waitForTimeout(1000);
  await row(page, "Checkout copy").click();
  await expect(page.locator(".toast")).toHaveText("The voice note waits unsent in Product photos");
  await row(page, "Product photos").click();
  const kept = page.locator(".message--owner").filter({ has: page.locator(".audio") });
  await expect(kept.locator(".failed-mark")).toContainText("Not sent: the chat closed while recording");
  await kept.locator(".failed-mark").click();
  await expect(kept.locator(".transcript")).toContainText("transcribed");
});

test("a voice note from the list closed without Send or Delete waits unsent in its chat", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").hover();
  // The row's own button: the overview's Ready list, once it arrives, has one for the same chat.
  await row(page, "Checkout copy").getByRole("button", { name: "Voice note to Checkout copy" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await page.waitForTimeout(1000);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".toast")).toHaveText("The voice note waits unsent in Checkout copy");
  await row(page, "Checkout copy").click();
  await expect(page.locator(".message--owner").last().locator(".failed-mark")).toContainText("Not sent: the voice note was closed");
});

test("queues messages for after the turn, edits and reorders them", async ({ page }) => {
  await open(page, "#/topic/t1");
  await expect(page.locator(".working")).toBeVisible();
  // Not a mode: Queue keeps this one message for after the turn; Ctrl+Enter does too.
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("first queued");
  await page.getByRole("button", { name: "Send", exact: true }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Queue for after this turn" }).click();
  await expect(field).toHaveValue("");
  await field.fill("second queued");
  await page.keyboard.press("Control+Enter");
  await expect(page.locator(".queue-bar")).toContainText("2 queued");
  await page.locator(".queue-bar").click();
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

test("searches titles, messages, and exited conversations", async ({ page }) => {
  await open(page);
  const search = page.getByLabel("Search chats");
  const list = page.locator(".sidebar .list");
  await expect(search).toHaveAttribute("placeholder", "Chats and projects");
  // Titles first: messages are searched only once picked.
  await search.fill("anchor");
  await expect(page.getByRole("radio", { name: "Titles" })).toHaveAttribute("aria-checked", "true");
  await expect(list).toHaveAttribute("aria-busy", "false");
  await expect(page.locator(".hit")).toHaveCount(0);
  await page.getByRole("radio", { name: "Messages" }).click();
  await expect(search).toHaveAttribute("placeholder", "Messages");
  await expect(page.locator(".hit", { hasText: "Where should the HUD anchor" })).toBeVisible();
  // A match shows as plain text, as the chat list previews it.
  const master = page.locator(".hit", { hasText: "Release notes needs an approval" });
  await expect(master).toBeVisible();
  await expect(master).not.toContainText("**");
  await page.getByRole("radio", { name: "Titles" }).click();
  await expect(page.locator(".hit")).toHaveCount(0);
  // Clearing the search forgets the scope: the next one starts on titles.
  await page.getByRole("radio", { name: "All" }).click();
  await expect(page.locator(".hit").first()).toBeVisible();
  await search.fill("");
  await search.fill("anchor");
  await expect(page.getByRole("radio", { name: "Titles" })).toHaveAttribute("aria-checked", "true");
  await expect(list).toHaveAttribute("aria-busy", "false");
  await expect(page.locator(".hit")).toHaveCount(0);
  await search.fill("coach");
  await expect(page.locator(".row--history", { hasText: "Personal coach" })).toBeVisible();
  await search.fill("checkout");
  await expect(row(page, "Checkout copy")).toBeVisible();
  await expect(row(page, "Release notes")).toHaveCount(0);
  // Down moves into the results; Enter opens the top one.
  await search.press("ArrowDown");
  await expect(row(page, "Checkout copy").locator(".row__link")).toBeFocused();
  await search.press("Enter");
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("searches inside a chat and steps between matches", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.locator(".chat__scroll").click();
  await page.keyboard.press("/");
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

test("starts a new agent in a project without agents", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("radio", { name: "Codex" }).click();
  await expect(dialog.locator(".project-option", { hasText: "muxscope" })).toContainText("4 live");
  await dialog.getByLabel("Find a project").fill("dot");
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  await expect(page.locator(".toast")).toContainText("Starting an agent in dot");
  await expect(page.locator(".sidebar .row:not(.row--launch)", { hasText: "New codex" })).toBeVisible();
});

test("shows a new agent starting in its project until its chat appears", async ({ page }) => {
  await open(page, "#/", {}, { launch: 2500 });
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("radio", { name: "Codex" }).click();
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  const dot = page.locator(".sidebar").getByRole("region", { name: "dot", exact: true });
  const placeholder = dot.locator(".row--launch");
  await expect(placeholder.locator(".row__title")).toHaveText("New Codex");
  await expect(placeholder.locator(".row__subtitle")).toHaveText("Starting…");
  await expect(placeholder.locator(".state-dot.is-starting")).toBeVisible();
  // Its own chat takes its place, still starting at first.
  const started = dot.locator(".row:not(.row--launch)", { hasText: "New codex" });
  await expect(started).toBeVisible({ timeout: 8000 });
  await expect(placeholder).toHaveCount(0);
  await expect(dot.locator(".row")).toHaveCount(1);
});

test("opens a new agent's chat once it appears", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("radio", { name: "Codex" }).click();
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  await expect(page.getByRole("main", { name: "New codex" })).toBeVisible({ timeout: 8000 });
  expect(new URL(page.url()).hash).toMatch(/^#\/topic\/t\d+$/);
});

test("leaves the owner where they are when they opened another chat while it started", async ({ page }) => {
  await open(page, "#/topic/t4", {}, { launch: 2500 });
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("radio", { name: "Codex" }).click();
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  await row(page, "Product photos").click();
  await expect(page.locator(".sidebar .row:not(.row--launch)", { hasText: "New codex" })).toBeVisible({ timeout: 8000 });
  await page.waitForTimeout(500);
  await expect(page.getByRole("main", { name: "Product photos" })).toBeVisible();
});

test("opens a new manager's chat once it appears", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Checkout copy" }).click();
  await selectionBar(page).getByRole("button", { name: "New Manager" }).click();
  await page.getByRole("dialog", { name: "New manager" }).getByRole("button", { name: "Start manager" }).click();
  await expect(page.getByRole("main", { name: "New manager" })).toBeVisible({ timeout: 8000 });
});

test("pins projects and chats, and reorders pins", async ({ page }) => {
  await open(page);
  const project = page.locator(".project", { hasText: "acme-art.shop" });
  await project.hover();
  await project.getByRole("button", { name: "Actions for acme-art.shop" }).click();
  await page.getByRole("menuitem", { name: "Pin project" }).click();
  await expect(page.locator(".project__name").first()).toHaveText("acme-art.shop");
  await row(page, "Fix the HUD resize").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Pin", exact: true }).click();
  const mux = page.locator(".group", { hasText: "muxscope" });
  await expect(mux.locator(".row__title").first()).toHaveText("Fix the HUD resize");
  await page.reload();
  await expect(page.locator(".project__name").first()).toHaveText("acme-art.shop");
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
  await expect(model.getByText("Opus 5.5")).toBeVisible();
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
  await expect(model.getByText("Opus 5.5")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Refresh" })).toBeEnabled();
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);
  // Master has it too; the Muxscope commands chat does not.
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
  await expect(omp.getByRole("region", { name: "Model" })).toContainText("Anthropic");
  await expect(omp.getByRole("region", { name: "Context" })).toContainText("48.2k tokens in context");
  await expect(omp.getByRole("meter")).toHaveCount(0);
  await expect(omp.getByRole("region", { name: "This session" })).toContainText("Cost$1.23");
  await expect(omp.getByRole("region", { name: "Limits" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // OpenCode keeps nothing Muxscope reads.
  await row(page, "Product photos").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  const unsupported = page.getByRole("dialog", { name: "Product photos" });
  await expect(unsupported.getByText("Muxscope can’t read usage for OpenCode agents yet.")).toBeVisible();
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
  await open(page, "#/topic/t1", {}, { "agents.info": 300 });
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
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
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

test("replaces the connection when the page returns after a while hidden", async ({ page }) => {
  await page.addInitScript(() => {
    const Native = window.WebSocket;
    const counted = window as unknown as { sockets: number };
    counted.sockets = 0;
    window.WebSocket = class extends Native {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        counted.sockets++;
      }
    };
    let state: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    (window as unknown as { show: (shown: boolean) => void }).show = (shown) => {
      state = shown ? "visible" : "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
    };
  });
  await page.clock.install();
  await open(page);
  const sockets = () => page.evaluate(() => (window as unknown as { sockets: number }).sockets);
  const show = (shown: boolean) => page.evaluate((shown) => (window as unknown as { show: (s: boolean) => void }).show(shown), shown);
  const before = await sockets();
  // A short look elsewhere keeps the connection.
  await show(false);
  await page.clock.fastForward(4_500);
  await show(true);
  expect(await sockets()).toBe(before);
  // Over 5 s away, as iOS counts it, the link is replaced.
  await show(false);
  await page.clock.fastForward(5_500);
  await show(true);
  await expect.poll(sockets).toBe(before + 1);
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
});

test("refreshes a chat to bring back a reply it missed", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/missed?topic=t4&text=${encodeURIComponent("The reply that got lost")}`);
  await expect(page.getByText("The reply that got lost")).toHaveCount(0);
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect(page.getByRole("main", { name: "Checkout copy" }).getByText("The reply that got lost")).toBeVisible();
  await expect(page.locator(".toast")).toHaveText("Up to date");
});

test("takes long frames deflated and shows what they carry", async ({ page }) => {
  await page.addInitScript(() => {
    const Native = window.WebSocket;
    const counted = window as unknown as { binary: number };
    counted.binary = 0;
    window.WebSocket = class extends Native {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        this.addEventListener("message", (event) => {
          if (event.data instanceof ArrayBuffer) counted.binary++;
        });
      }
    };
  });
  await open(page);
  // The snapshot is long enough to come deflated; the chat list is drawn from it.
  expect(await page.evaluate(() => (window as unknown as { binary: number }).binary)).toBeGreaterThan(0);
  await expect(row(page, "Checkout copy")).toBeVisible();
});

test("refreshes with what it holds, so a snapshot leaves out history it has", async ({ page }) => {
  await page.addInitScript(() => {
    const sent = window.WebSocket.prototype.send;
    const hellos: Record<string, unknown>[] = [];
    (window as unknown as { hellos: typeof hellos }).hellos = hellos;
    window.WebSocket.prototype.send = function (data) {
      try {
        const frame = JSON.parse(String(data));
        if (frame.type === "hello") hellos.push(frame);
      } catch {}
      return sent.call(this, data);
    };
  });
  await open(page, "#/topic/master");
  const chat = page.getByRole("main", { name: "Master" });
  await expect(chat.getByText("What needs my attention today?")).toBeVisible();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect(page.locator(".toast")).toHaveText("Up to date");
  const hello = await page.evaluate(() => (window as unknown as { hellos: { epoch: string; known?: string[] }[] }).hellos.at(-1));
  expect(hello?.epoch).toBe("");
  expect(hello?.known?.length).toBeGreaterThan(0);
  // Left out of the snapshot, the history it held is still shown.
  await expect(chat.getByText("What needs my attention today?")).toBeVisible();
});

test("previews a chat's end beside its menu", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").click({ button: "right" });
  await expect(page.locator(".preview")).toContainText("Almost yours");
});

test("checks status and the terminal without posting in the chat", async ({ page }) => {
  await open(page, "#/topic/t4");
  const before = await page.locator(".message").count();
  await page.locator(".inspector").getByRole("button", { name: "Status" }).click();
  await expect(page.locator(".inspector .status-reply")).toContainText("Working on the web client");
  await page.locator(".inspector").getByRole("button", { name: "Terminal" }).click();
  await expect(page.locator(".inspector .terminal pre")).toContainText("33 pass");
  expect(await page.locator(".message").count()).toBe(before);
});

test("shows status in a dialog on a narrower window", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page, "#/topic/t4");
  await page.getByRole("button", { name: "Check status" }).click();
  await expect(page.getByRole("dialog")).toContainText("Working on the web client");
});

test("stops an agent after confirming, without a message in its chat", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "send" || frame.type === "agents") sent.push(frame);
      } catch {}
    }),
  );
  await open(page, "#/topic/t4", {}, { "agents.stop": 1200 });
  const before = await page.locator(".message").count();
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  await expect(page.locator(".chat__head").getByRole("status", { name: "Stopping" })).toBeVisible();
  await expect(row(page, "Checkout copy").getByRole("status", { name: "Stopping" })).toBeVisible();
  await expect(page.locator(".chat__title")).toContainText("Exited");
  await expect(page.getByRole("status", { name: "Stopping" })).toHaveCount(0);
  expect(await page.locator(".message").count()).toBe(before);
  expect(sent.filter((f) => f.type === "send")).toEqual([]);
  expect(sent.filter((f) => f.action === "stop").map((f) => f.args)).toEqual([{ topic: "t4" }]);
  await expect(page.locator(".toast")).toHaveCount(0);
  // A refusal is shown as is, and the agent keeps running.
  await fetch(`${MOCK}/fail?request=agents.stop&message=${encodeURIComponent("Nothing was stopped: answer its question first.")}`);
  await row(page, "Web client parity").click();
  await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  await expect(page.locator(".toast--error")).toHaveText("Nothing was stopped: answer its question first.");
  await expect(page.locator(".chat__title")).toContainText("Running");
});

test("puts Interrupt first in an agent chat's menu, usable only mid-turn", async ({ page }) => {
  const menu = page.getByRole("menu");
  for (const size of [{ width: 1280, height: 800 }, { width: 1920, height: 1080 }, { width: 5120, height: 2160 }, { width: 390, height: 844 }]) {
    await open(page, "#/topic/t1");
    await page.setViewportSize(size);
    await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
    await expect(menu.getByRole("menuitem").first()).toHaveText("Interrupt");
    await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toBeEnabled();
    await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toBeInViewport();
    await page.keyboard.press("Escape");
  }
  // On a phone too, it ends the turn.
  await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
  await menu.getByRole("menuitem", { name: "Interrupt" }).click();
  await expect(page.locator(".chat__title")).toContainText("Ready");
  // Its place stays put where there is no turn to end.
  await page.setViewportSize({ width: 1600, height: 1000 });
  await open(page, "#/topic/t2");
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("button", { name: "More", exact: true }).click();
  await expect(menu.getByRole("menuitem").first()).toHaveText("Interrupt");
  await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await page.keyboard.press("Escape");
  // Muxscope's own chat has no agent to interrupt.
  await page.goto("/#/root");
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await expect(menu.getByRole("menuitem").first()).toHaveText("Voice mode");
  await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toHaveCount(0);
});

test("interrupts a running agent's turn once, without a message in its chat", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "send" || frame.type === "agents") sent.push(frame);
      } catch {}
    }),
  );
  await open(page, "#/topic/t1", {}, { "agents.interrupt": 1200 });
  const chat = page.getByRole("main", { name: "Web client parity" });
  const before = await page.locator(".message").count();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Interrupt" }).click();
  await expect(page.locator(".chat__head").getByRole("status", { name: "Interrupting" })).toBeVisible();
  // While it is on its way, another cannot be sent.
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(page.locator(".chat__title")).toContainText("Ready");
  await expect(page.getByRole("status", { name: "Interrupting" })).toHaveCount(0);
  expect(await page.locator(".message").count()).toBe(before);
  expect(sent.filter((f) => f.type === "send")).toEqual([]);
  expect(sent.filter((f) => f.action === "interrupt").map((f) => f.args)).toEqual([{ topic: "t1" }]);
  await expect(page.locator(".toast")).toHaveCount(0);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
});

test("shows why an interrupt was refused, and the turn goes on", async ({ page }) => {
  // The turn ends on its own before the interrupt reaches the agent.
  await open(page, "#/topic/t4", {}, { "agents.interrupt": 4000 });
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  await expect(page.locator(".chat__title")).toContainText("Running");
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Interrupt" }).click();
  await expect(page.locator(".message--agent", { hasText: "Here is my answer" })).toBeVisible({ timeout: 8000 });
  await expect(page.locator(".toast--error")).toHaveText("The agent isn't working on a turn. Nothing was interrupted.", { timeout: 8000 });
  await expect(page.locator(".chat__title")).toContainText("Ready");
});

test("deletes an agent only after the router's confirmation", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await page.getByRole("menuitem", { name: "Delete agent and chat" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Ask to delete" }).click();
  await page.getByRole("button", { name: "Yes, delete" }).click();
  await expect(row(page, "Product photos")).toHaveCount(0);
});

test("opens photos in the viewer and steps through them", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.locator(".tile").first().click();
  const gallery = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(gallery).toContainText("1 of 5");
  await page.keyboard.press("ArrowRight");
  await expect(gallery).toContainText("2 of 5");
  await page.keyboard.press("Escape");
  await expect(gallery).toHaveCount(0);
});

test("renders an interactive page offline, and its older reply handler sends from it", async ({ page }) => {
  await open(page, "#/topic/t2");
  const frame = page.frameLocator(".page-card iframe");
  await expect(page.locator(".page-card__title")).toHaveText("HUD anchor options");
  // The page shows once it has said how tall it is.
  await expect(page.locator(".page-card iframe")).toBeVisible();
  // The chat settles at its end as its photos load; a click while it moves can miss.
  await page.waitForTimeout(1000);
  await frame.getByRole("button", { name: "Top right" }).click();
  const sent = page.locator(".message--owner", { hasText: "Use the top right anchor" });
  await expect(sent.locator(".from-page")).toHaveText("from HUD anchor options");
  await expect(sent.locator(".receipt")).toHaveText("Read");
  await expect(page.getByLabel("Message", { exact: true })).toHaveValue("");
  await expect(frame.locator("body")).toHaveAttribute("data-net", "blocked");
});

/** A page the agent sends to a chat, as a reply carrying it. */
async function postPage(html: string, topic = "t4", name = "2026-10-31-test-page.html") {
  const response = await fetch(`${MOCK}/page?topic=${topic}&name=${name}`, { method: "POST", body: html });
  expect(response.ok).toBe(true);
}

/** A page that tries to send at once, right after a click, and five seconds after one, and says what happened. */
const SEND_TEST = `<!doctype html><html><head><title>Send test</title></head><body>
<button id="now">Send now</button> <button id="later">Send later</button> <button id="old">Old handler</button>
<p id="load"></p><p id="out"></p><p id="token"></p>
<script>
const say = (id, text) => (document.getElementById(id).textContent = text);
// The page's own code never sees the token Muxscope's script used.
say("token", document.scripts.length === 1 ? "token hidden" : "token visible");
muxscope.send("Sent on load").then(() => say("load", "load: sent"), (e) => say("load", "load: refused"));
window.webkit.messageHandlers.muxscope.postMessage({ reply: "Old handler on load" });
document.getElementById("now").onclick = () => muxscope.send("Sent after a click").then((v) => say("out", "now: sent " + v), (e) => say("out", "now: " + e.message));
document.getElementById("later").onclick = () => { say("out", "waiting"); setTimeout(() => muxscope.send("Sent too late").then(() => say("out", "later: sent"), (e) => say("out", "later: " + e.message)), 5300); };
document.getElementById("old").onclick = () => window.webkit.messageHandlers.muxscope.postMessage({ reply: "Old handler after a click" });
</script></body></html>`;

test("a page sends only within five seconds of a click on it, and never on its own", async ({ page }) => {
  await open(page, "#/topic/t4");
  await postPage(SEND_TEST);
  const card = page.locator(".page-card", { hasText: "Send test" });
  const frame = card.frameLocator("iframe");
  await expect(frame.locator("#load")).toHaveText("load: refused");
  await expect(frame.locator("#token")).toHaveText("token hidden");
  await frame.getByRole("button", { name: "Send now" }).click();
  await expect(frame.locator("#out")).toHaveText("now: sent null");
  const sent = page.locator(".message--owner", { hasText: "Sent after a click" });
  await expect(sent.locator(".from-page")).toHaveText("from Send test");
  await frame.getByRole("button", { name: "Old handler" }).click();
  await expect(page.locator(".message--owner", { hasText: "Old handler after a click" })).toBeVisible();
  await frame.getByRole("button", { name: "Send later" }).click();
  await expect(frame.locator("#out")).toHaveText("later: muxscope.send works only within 5 seconds of a tap or key press on the page", { timeout: 9000 });
  // Nothing it tried without the owner reached the chat.
  for (const text of ["Sent on load", "Old handler on load", "Sent too late"]) await expect(page.locator(".message", { hasText: text })).toHaveCount(0);
});

test("the pages skill's starter page saves each set and sends the session from a tap", async ({ page }) => {
  // The page agents start from, as the skill teaches it.
  const skill = readFileSync(new URL("../../integrations/skills/muxscope-pages/SKILL.md", import.meta.url), "utf8");
  const starter = /```html\n([^]*?)\n```/.exec(skill)![1];
  await open(page, "#/topic/t7");
  await postPage(starter, "t7", "2026-10-31-starter-log.html");
  // It is titled as the chat's own log, so it is told apart as the newest card.
  await expect(page.locator(".page-card")).toHaveCount(3);
  await page.locator(".page-card").last().getByRole("button", { name: "Open full size" }).click();
  const viewer = page.getByRole("dialog").last();
  const frame = viewer.frameLocator("iframe");
  const row = frame.locator('[data-key="0-1"]');
  await row.getByLabel("kg").fill("102.5");
  await row.getByRole("button", { name: "Done" }).click();
  await expect(frame.locator("#status")).toHaveText("1 set logged");
  // Saved a moment after the change, it comes back when the page opens again.
  await page.waitForTimeout(800);
  await viewer.getByRole("button", { name: "Close" }).click();
  await page.locator(".page-card").last().getByRole("button", { name: "Open full size" }).click();
  await expect(page.getByRole("dialog").last().frameLocator("iframe").locator('[data-key="0-1"].is-done [data-field="kg"]')).toHaveValue("102.5");
  const again = page.getByRole("dialog").last();
  await again.frameLocator("iframe").getByRole("button", { name: "Send" }).click();
  await expect(again.frameLocator("iframe").locator("#status")).toHaveText("Sent");
  const panel = again.getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__text")).toHaveText("Logged: Squat: 102.5x5");
  await expect(panel.getByLabel("Reply")).toContainText("Here is my answer to", { timeout: 8000 });
});

test("the viewer shows what a page sent, then the agent's work and reply, and opens the chat", async ({ page }) => {
  await open(page, "#/topic/t7");
  await page.locator(".page-card", { hasText: "Training log" }).getByRole("button", { name: "Open full size" }).click();
  const viewer = page.getByRole("dialog", { name: "Training log" });
  const frame = viewer.frameLocator("iframe");
  await expect(frame.getByText("No sets yet")).toBeVisible();
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Send to coach" }).click();
  await expect(frame.getByRole("status")).toHaveText("Sent to your coach");
  const panel = viewer.getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__label")).toHaveText("Sent to Training coach");
  await expect(panel.locator(".sent-panel__text")).toHaveText("Today's sets:\n1. Squat 8 × 80 kg");
  await expect(panel.locator(".sent-panel__working")).toBeVisible();
  await expect(panel.getByLabel("Reply")).toContainText("Here is my answer to", { timeout: 8000 });
  await expect(panel.locator(".sent-panel__working")).toHaveCount(0);
  // The agent has it: its receipt follows the delivery checks.
  await expect(panel.locator(".receipt")).toHaveText("Read");
  // The chat holds the same exchange, with the page named.
  await panel.getByRole("button", { name: "Open chat" }).click();
  await expect(viewer).toHaveCount(0);
  await expect(page.locator(".message--owner", { hasText: "1. Squat 8 × 80 kg" }).locator(".from-page")).toHaveText("from Training log");
});

test("a page's saved state comes back when it is opened again, here and after a reload", async ({ page }) => {
  await open(page, "#/topic/t7");
  const openLog = async () => {
    await page.locator(".page-card", { hasText: "Training log" }).getByRole("button", { name: "Open full size" }).click();
    return page.getByRole("dialog", { name: "Training log" });
  };
  let viewer = await openLog();
  let frame = viewer.frameLocator("iframe");
  await frame.getByLabel("Reps").fill("5");
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByLabel("Exercise").fill("Bench");
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await viewer.getByRole("button", { name: "Close" }).click();
  await expect(viewer).toHaveCount(0);
  viewer = await openLog();
  frame = viewer.frameLocator("iframe");
  await expect(frame.getByRole("list", { name: "Sets" }).getByRole("listitem")).toHaveText(["1. Squat5 × 80 kg", "2. Bench5 × 80 kg"]);
  await page.reload();
  viewer = await openLog();
  await expect(viewer.frameLocator("iframe").getByRole("listitem")).toHaveText(["1. Squat5 × 80 kg", "2. Bench5 × 80 kg"]);
});

test("pins a page from its card, opens it from the strip, and unpins it from the viewer, without moving the chat", async ({ page }) => {
  await open(page, "#/topic/t2");
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await expect(strip).toHaveCount(0);
  await expect(page.locator(".page-card iframe")).toBeVisible();
  await page.waitForTimeout(1000);
  const last = page.locator(".message").last();
  const before = (await last.boundingBox())!;
  await page.locator(".page-card").getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Pin to chat" }).click();
  await expect(strip.locator(".page-pins__label")).toHaveText("Pinned page");
  await expect(strip.locator(".page-pins__title")).toHaveText("HUD anchor options");
  await expect(page.locator(".page-card").getByLabel("Pinned")).toBeVisible();
  // The chat's end stays where it was.
  await page.waitForTimeout(300);
  expect((await last.boundingBox())!.y).toBeCloseTo(before.y, 0);
  await strip.getByRole("button", { name: "Open HUD anchor options" }).click();
  const viewer = page.getByRole("dialog", { name: "HUD anchor options" });
  await expect(viewer.frameLocator("iframe").getByRole("button", { name: "Top right" })).toBeVisible();
  await viewer.getByRole("button", { name: "Unpin from chat" }).click();
  await expect(strip).toHaveCount(0);
  // The viewer stays open; pinning again from it brings the strip back.
  await viewer.getByRole("button", { name: "Pin to chat" }).click();
  await expect(strip.locator(".page-pins__title")).toHaveText("HUD anchor options");
  await viewer.getByRole("button", { name: "Close" }).click();
  await strip.getByRole("button", { name: "Unpin HUD anchor options" }).click();
  await expect(strip).toHaveCount(0);
  await expect(page.locator(".page-card").getByLabel("Pinned")).toHaveCount(0);
});

test("lists several pins newest first, opens one, and unpins from the list", async ({ page }) => {
  await open(page, "#/topic/t7");
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await expect(strip.locator(".page-pins__label")).toHaveText("2 pinned pages");
  await expect(strip.locator(".page-pins__title")).toHaveText("Training log");
  const toggle = strip.getByRole("button", { name: "2 pinned pages, newest Training log" });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(strip.locator(".page-pins__entry")).toHaveText(["Training log", "Weekly plan"]);
  await strip.getByRole("button", { name: "Weekly plan", exact: true }).click();
  const viewer = page.getByRole("dialog", { name: "Weekly plan" });
  await expect(viewer.frameLocator("iframe").getByRole("heading", { name: "This week" })).toBeVisible();
  await viewer.getByRole("button", { name: "Close" }).click();
  await expect(strip.locator(".page-pins__entry")).toHaveCount(0);
  await toggle.click();
  await strip.getByRole("button", { name: "Unpin Weekly plan" }).click();
  await expect(strip.locator(".page-pins__label")).toHaveText("Pinned page");
  await expect(strip.locator(".page-pins__title")).toHaveText("Training log");
  await strip.getByRole("button", { name: "Open Training log" }).click();
  await expect(page.getByRole("dialog", { name: "Training log" }).frameLocator("iframe").getByRole("button", { name: "Log set" })).toBeVisible();
});

test("a strip appearing or going keeps what the reader sees in place when scrolled up", async ({ page }) => {
  await open(page, "#/topic/t4");
  await postPage("<title>Checklist</title><p>Items</p>", "t4", "2026-10-31-checklist.html");
  const card = page.locator(".page-card", { hasText: "Checklist" });
  await card.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Pin to chat" }).click();
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await expect(strip).toBeVisible();
  const scroller = page.locator(".chat__scroll");
  await scroller.evaluate((el) => (el.scrollTop = el.scrollHeight / 2));
  const paragraph = page.locator(".md p", { hasText: "Paragraph 15:" });
  // Late content (the page card, fonts, replies to requests sent on connecting) settles first:
  // measure once the paragraph has stayed put for half a second, not one poll's tick.
  const settled = async () => {
    let last = Number.NaN;
    let still = 0;
    await expect
      .poll(async () => {
        const y = (await paragraph.boundingBox())!.y;
        still = y === last ? still + 1 : 0;
        last = y;
        return still >= 4;
      }, { intervals: [125], timeout: 10_000 })
      .toBe(true);
    return last;
  };
  const before = await settled();
  await strip.getByRole("button", { name: "Unpin Checklist" }).click();
  await expect(strip).toHaveCount(0);
  expect(await settled()).toBeCloseTo(before, 0);
});

test("a page link opens its page full size once connected, bound to its chat", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.goto("/?page=2026-10-31-training-log#/topic/t4");
  const viewer = page.getByRole("dialog", { name: "Training log" });
  const frame = viewer.frameLocator("iframe");
  await expect(frame.getByRole("button", { name: "Log set" })).toBeVisible();
  // The address loses the link, so a reload doesn't open it again.
  await expect(page).toHaveURL(/\/#\/topic\/t4$/);
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Send to coach" }).click();
  const panel = viewer.getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__label")).toHaveText("Sent to Training coach");
  await expect(panel.getByLabel("Reply")).toContainText("Here is my answer to", { timeout: 8000 });
  await panel.getByRole("button", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await expect(page.locator(".message--owner", { hasText: "1. Squat 8 × 80 kg" }).locator(".from-page")).toHaveText("from Training log");
});

test("a page link waits through pairing, and a page without a chat keeps its state but cannot send", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/?page=2026-10-31-stretches");
  await page.getByLabel("Pairing code").fill("mock-mock-mock-mock-mock");
  await page.getByRole("button", { name: "Pair", exact: true }).last().click();
  const viewer = page.getByRole("dialog", { name: "Stretches" });
  const frame = viewer.frameLocator("iframe");
  await frame.getByLabel("Hips, 60 seconds a side").check();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Done" }).click();
  await expect(frame.getByRole("status")).toHaveText("Not sent: This page was opened from a link without its chat, so it cannot send to an agent");
  await expect(viewer.getByRole("button", { name: "Pin to chat" })).toHaveCount(0);
  await viewer.getByRole("button", { name: "Close" }).click();
  await page.goto("/?page=2026-10-31-stretches");
  await expect(page.getByRole("dialog", { name: "Stretches" }).frameLocator("iframe").getByLabel("Hips, 60 seconds a side")).toBeChecked();
});

test("a link in a message opens the page the reply carries, or the one Muxscope's address names", async ({ page }) => {
  await open(page, "#/topic/t7");
  await page.locator(".message", { hasText: "Here is this week's plan" }).getByRole("link", { name: "Training log" }).click();
  const viewer = page.getByRole("dialog", { name: "Training log" });
  await expect(viewer.frameLocator("iframe").getByRole("button", { name: "Log set" })).toBeVisible();
  await viewer.getByRole("button", { name: "Close" }).click();
  // A link to a page this chat never carried opens it by name.
  const address = new URL("/?page=2026-10-31-stretches", page.url()).href;
  expect((await fetch(`${MOCK}/say?topic=t7&text=${encodeURIComponent(`Stretch after: [Stretches](${address})`)}`)).ok).toBe(true);
  await page.getByRole("main").getByRole("link", { name: "Stretches", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Stretches" }).frameLocator("iframe").getByRole("heading", { name: "Cool-down stretches" })).toBeVisible();
  expect(page.context().pages()).toHaveLength(1);
});

/** Records the tones Web Audio starts, by frequency, and lets a test hide the tab and see notifications. */
async function watchAlerts(page: Page) {
  await page.addInitScript(() => {
    const seen = { tones: [] as number[], notes: [] as { title: string; body?: string }[], hidden: false };
    (window as unknown as { seen: typeof seen }).seen = seen;
    const start = OscillatorNode.prototype.start;
    OscillatorNode.prototype.start = function (when?: number) {
      seen.tones.push(Math.round(this.frequency.value));
      return start.call(this, when);
    };
    Object.defineProperty(document, "visibilityState", { get: () => (seen.hidden ? "hidden" : "visible") });
    class FakeNotification {
      static permission = "granted";
      static requestPermission = async () => "granted";
      onclick: (() => void) | null = null;
      constructor(title: string, options?: { body?: string }) {
        seen.notes.push({ title, body: options?.body });
      }
      close() {}
    }
    (window as unknown as { Notification: unknown }).Notification = FakeNotification;
  });
  type Seen = { tones: number[]; notes: { title: string; body?: string }[] };
  return {
    seen: () => page.evaluate(() => (window as unknown as { seen: Seen }).seen),
    clear: () => page.evaluate(() => ((window as unknown as { seen: Seen }).seen.tones.length = 0)),
    hide: (hidden: boolean) => page.evaluate((value) => ((window as unknown as { seen: { hidden: boolean } }).seen.hidden = value), hidden),
  };
}

/** Reloads the full state from the open chat's menu, as a snapshot. */
async function refresh(page: Page) {
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect(page.locator(".toast")).toHaveText("Up to date");
}

/** An agent's alert falls due: live now, `age` ms after it was raised, or only in the next snapshot. */
async function fireAlert(topic: string, text: string, options: { sound?: string; age?: number; quiet?: boolean } = {}) {
  const query = new URLSearchParams({ topic, text, sound: options.sound ?? "ping", age: String(options.age ?? 0) });
  if (options.quiet) query.set("quiet", "1");
  expect((await fetch(`${MOCK}/alert?${query}`)).ok).toBe(true);
}

/** The number in the page's title, the unread total of unmuted chats. */
async function titleCount(page: Page): Promise<number> {
  return Number(/^\((\d+)\)/.exec(await page.title())?.[1] ?? 0);
}

test("mutes and unmutes a chat from its row and its chat: a muted glyph, no notification but its alerts, and none of the page's unread total", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/", { notifications: "true" });
  const muted = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Muted" });
  // Resumed audit's manager started it, so it came muted; its board window says so too.
  await expect(muted(row(page, "Resumed audit"))).toBeVisible();
  await expect(muted(canvasWindow(page, "Resumed audit"))).toBeVisible();
  await expect(muted(row(page, "Checkout copy"))).toHaveCount(0);
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
  const before = await titleCount(page);
  // The row's menu mutes it; its own unread count stays, and the page's total leaves it out.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Mute", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Muted Checkout copy");
  await expect(muted(row(page, "Checkout copy"))).toBeVisible();
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
  await expect.poll(() => titleCount(page)).toBe(before - 2);
  // A reply in a muted chat notifies nothing; an unmuted chat's does, and the muted chat's alert still sounds.
  await fetch(`${MOCK}/say?topic=t4&text=${encodeURIComponent("Shorter copy is in.")}`);
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("3");
  await fetch(`${MOCK}/say?topic=t5&text=${encodeURIComponent("The photos are cropped.")}`);
  await expect.poll(async () => (await alerts.seen()).notes.map((n) => n.title)).toEqual(["Product photos"]);
  await fireAlert("t4", "Check the checkout now", { sound: "chime" });
  await expect.poll(async () => (await alerts.seen()).tones.length).toBeGreaterThan(0);
  expect((await alerts.seen()).notes.map((n) => n.title)).toEqual(["Product photos"]);
  // The chat's header shows it, and its menu unmutes it.
  await row(page, "Checkout copy").click();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(muted(chat.locator(".chat__head"))).toBeVisible();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Unmute" }).click();
  await expect(page.locator(".toast")).toHaveText("Unmuted Checkout copy");
  await expect(muted(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(muted(row(page, "Checkout copy"))).toHaveCount(0);
  // /mute typed in the chat does the same, through Muxscope.
  await page.getByLabel("Message", { exact: true }).fill("/mute");
  await page.keyboard.press("Enter");
  await expect(muted(chat.locator(".chat__head"))).toBeVisible();
  await expect(chat.locator(".message--agent", { hasText: "Muted. This chat no longer notifies you" })).toBeVisible();
});

test("keeps and stops keeping a chat from its row and its chat, and /keep does the same: a bookmark beside it, never on the Master", async ({ page }) => {
  await open(page);
  const kept = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Kept" });
  await expect(kept(row(page, "Training coach"))).toHaveCount(0);
  // The Master is never auto-deleted, so its menu has no Keep.
  await row(page, "Master").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Mute", exact: true })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Keep", exact: true })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // The row's menu keeps it; its board window says so too.
  await row(page, "Training coach").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Keeping Training coach");
  await expect(kept(row(page, "Training coach"))).toBeVisible();
  await expect(kept(canvasWindow(page, "Training coach"))).toBeVisible();
  // The chat's header shows it, and its menu stops keeping it.
  await row(page, "Training coach").click();
  const chat = page.getByRole("main", { name: "Training coach" });
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Don’t keep" }).click();
  await expect(page.locator(".toast")).toHaveText("No longer keeping Training coach");
  await expect(kept(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(kept(row(page, "Training coach"))).toHaveCount(0);
  // /keep typed in the chat does the same, through Muxscope, and /unkeep undoes it.
  await page.getByLabel("Message", { exact: true }).fill("/keep");
  await page.keyboard.press("Enter");
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await expect(chat.locator(".message--agent", { hasText: "Kept. Auto-delete never removes this conversation." })).toBeVisible();
  await page.getByLabel("Message", { exact: true }).fill("/unkeep");
  await page.keyboard.press("Enter");
  await expect(kept(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(chat.locator(".message--agent", { hasText: "No longer kept." })).toBeVisible();
});

test("a stopped conversation says when auto-delete removes it, a kept one never does, and History keeps entries with or without a chat", async ({ page }) => {
  await open(page);
  const kept = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Kept" });
  const history = (title: string) => page.locator(".sidebar .row--history", { hasText: title });
  await page.getByRole("radio", { name: "History" }).click();
  // The coach is kept, so it never goes; a project auto-delete skips shows nothing either.
  await expect(kept(history("Personal coach"))).toBeVisible();
  await expect(history("Personal coach")).not.toContainText("Deletes in");
  await expect(history("Old pricing experiment")).not.toContainText("Deletes in");
  // Days, or hours within the day; live agents never.
  await expect(history("Health check").locator(".deletes-in")).toHaveText("Deletes in 2d");
  await expect(history("Flaky test triage").locator(".deletes-in")).toHaveText("Deletes in 10h");
  await expect(history("Checkout copy").locator(".deletes-in")).toHaveCount(0);
  // An entry without a chat keeps by its conversation key, from its actions button.
  await history("Flaky test triage").getByRole("button", { name: "Actions for Flaky test triage" }).click();
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Keeping Flaky test triage");
  await expect(kept(history("Flaky test triage"))).toBeVisible();
  await expect(history("Flaky test triage").locator(".deletes-in")).toHaveCount(0);
  // A right-click stops keeping it, and its countdown is back.
  await history("Flaky test triage").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Don’t keep" }).click();
  await expect(page.locator(".toast")).toHaveText("No longer keeping Flaky test triage");
  await expect(kept(history("Flaky test triage"))).toHaveCount(0);
  await expect(history("Flaky test triage").locator(".deletes-in")).toHaveText("Deletes in 10h");
  // An entry with a chat keeps the chat: its header shows it, without a countdown.
  await history("Health check").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(kept(history("Health check"))).toBeVisible();
  await expect(history("Health check").locator(".deletes-in")).toHaveCount(0);
  await page.goto("/#/topic/t8");
  const chat = page.getByRole("main", { name: "Health check" });
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await expect(chat.locator(".chat__head .deletes-in")).toHaveCount(0);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Don’t keep" }).click();
  await expect(chat.locator(".chat__head")).toContainText("Exited");
  await expect(chat.locator(".chat__head .deletes-in")).toHaveText("Deletes in 2d");
  // An agent stopped now goes once the whole wait has passed, from the moment it stopped.
  await page.goto("/#/topic/t7");
  const coach = page.getByRole("main", { name: "Training coach" });
  await expect(coach.locator(".chat__head .deletes-in")).toHaveCount(0);
  await page.getByLabel("Message", { exact: true }).fill("/stop");
  await page.keyboard.press("Enter");
  await expect(coach.locator(".chat__head .deletes-in")).toHaveText("Deletes in 2d");
});

test("a prompt the owner did not send shows as a card from its sender: Markdown with working references, a few lines until Show more, and none of the owner's marks", async ({ page }) => {
  await open(page, "#/topic/t2");
  const manager = page.getByRole("main", { name: "Fix the HUD resize" });
  // Muxscope's update to the manager is not the owner's band.
  const update = manager.getByRole("group", { name: "Team update", exact: true });
  await expect(update).toBeVisible();
  const message = manager.locator(".message").filter({ has: page.getByRole("group", { name: "Team update", exact: true }) });
  await expect(message).not.toHaveClass(/message--owner/);
  await expect(message.locator(".bubble--owner")).toHaveCount(0);
  for (const mark of ["Sending", "Sent", "Delivered", "Accepted", "Rejected", "Waiting", "Read", "Not delivered"]) await expect(message.getByLabel(mark, { exact: true })).toHaveCount(0);
  await expect(message.getByRole("button", { name: /Resend|Retry/ })).toHaveCount(0);
  // Its Markdown renders; it is a few lines tall until opened.
  await expect(update.locator(".md li")).toHaveCount(4);
  const body = update.locator(".origin__body");
  const closed = (await body.boundingBox())!.height;
  await update.getByRole("button", { name: "Show more" }).click();
  await expect(update.getByRole("button", { name: "Show less" })).toBeVisible();
  await expect.poll(async () => (await body.boundingBox())!.height).toBeGreaterThan(closed + 20);
  await update.getByRole("button", { name: "Show less" }).click();
  await expect.poll(async () => (await body.boundingBox())!.height).toBe(closed);
  // Its reference opens the reply it names.
  await update.getByRole("link", { name: "Web client parity finished its plan" }).click();
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  const member = page.getByRole("main", { name: "Web client parity" });
  await expect(member.locator(".message.is-referenced")).toContainText("I read the protocol and the iOS sources.");
  // The manager's brief, from its transcript, names it; its name opens the manager's chat.
  const brief = member.getByRole("group", { name: "From Fix the HUD resize", exact: true });
  await expect(brief).toContainText("You're on my team.");
  await expect(brief.locator("strong")).toHaveText("web client");
  // Short, so nothing to open.
  await expect(brief.getByRole("button", { name: "Show more" })).toHaveCount(0);
  await brief.getByRole("link", { name: "Fix the HUD resize" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
});

test("a reference in a manager's message opens the reply it names, scrolled to and highlighted a moment", async ({ page }) => {
  // Short enough that the chat's end hides the reply.
  await page.setViewportSize({ width: 1280, height: 600 });
  await open(page, "#/topic/t2");
  const manager = page.getByRole("main", { name: "Fix the HUD resize" });
  const link = manager.getByRole("link", { name: "Web client parity planned the client" });
  // A new tab opens the same reply in this client.
  await expect(link).toHaveAttribute("href", /\/\?conversation=[0-9a-f]{32}&reply=[0-9a-f]{16}$/);
  await link.click();
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  const reply = chat.locator(".message.is-referenced");
  const opening = reply.getByText("I read the protocol and the iOS sources.");
  await expect(opening).toBeInViewport();
  // The highlight lasts a moment; the reply stays where it was shown.
  await expect(chat.locator(".message.is-referenced")).toHaveCount(0, { timeout: 5000 });
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
  // A link to a chat alone opens it.
  await row(page, "Fix the HUD resize").click();
  await manager.getByRole("link", { name: "Resumed audit" }).click();
  await expect(page).toHaveURL(/#\/topic\/t6$/);
  await expect(page.getByRole("main", { name: "Resumed audit" })).toBeVisible();
});

test("a deep link opens the chat and reply it names, and a reply or chat it cannot find says so", async ({ page }) => {
  await open(page, "#/topic/t2");
  const href = (await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("link", { name: "Web client parity planned the client" }).getAttribute("href"))!;
  const deep = new URL(href);
  await page.goto(deep.pathname + deep.search);
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(chat.locator(".message.is-referenced")).toContainText("I read the protocol and the iOS sources.");
  // The address loses the link once it is open.
  await expect(page).toHaveURL(/\/#\/topic\/t1$/);
  // A reply the chat does not have: the chat at its end, and a toast.
  const hash = deep.searchParams.get("conversation");
  await page.goto(`/?conversation=${hash}&reply=0000000000000000`);
  await expect(page.locator(".toast")).toHaveText("That reply isn’t in this chat; showing its end");
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect(chat.locator(".message.is-referenced")).toHaveCount(0);
  // A conversation Muxscope does not know: nothing opens.
  await page.goto(`/?conversation=${"0".repeat(32)}`);
  await expect(page.locator(".toast")).toHaveText("That conversation is no longer in Muxscope’s history");
});

test("an agent's alert shows with a bell and sounds when it arrives live, never when old or from a snapshot", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t7");
  const row = (text: string) => page.getByRole("group", { name: "Alert" }).filter({ hasText: text });
  // The fixture's alert came with the snapshot: it shows and stays quiet.
  await expect(row("Rest is over: start set 3 of squats.")).toBeVisible();
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  await fireAlert("t7", "Start set 4", { sound: "alarm" });
  await expect(row("Start set 4")).toBeVisible();
  await expect.poll(async () => (await alerts.seen()).tones.length).toBe(12);
  expect(new Set((await alerts.seen()).tones)).toEqual(new Set([988, 1319]));
  await alerts.clear();
  // Raised two minutes ago, as after the phone slept: it shows without a sound.
  await fireAlert("t7", "Late alert", { age: 120_000, sound: "bell" });
  await expect(row("Late alert")).toBeVisible();
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // So does one the next snapshot brings.
  await fireAlert("t7", "Snapshot alert", { quiet: true, sound: "chime" });
  await refresh(page);
  await expect(row("Snapshot alert")).toBeVisible();
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // The bell plays it again.
  await row("Snapshot alert").getByRole("button", { name: "Play the chime again" }).click();
  await expect.poll(async () => (await alerts.seen()).tones.length).toBeGreaterThan(0);
});

test("an alert sounds in another chat and, while the tab is hidden, notifies; Settings can quiet it", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  await fireAlert("t7", "Back to work", { sound: "chime" });
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Alert from Training coach: Back to work");
  await expect.poll(async () => (await alerts.seen()).tones.length).toBeGreaterThan(0);
  await alerts.hide(true);
  await fireAlert("t7", "Next set now", { sound: "ping" });
  await expect.poll(async () => (await alerts.seen()).notes).toEqual([{ title: "Training coach", body: "Next set now" }]);
  await alerts.hide(false);
  await alerts.clear();
  await page.goto("/#/settings");
  await page.getByRole("switch", { name: "Alert sounds" }).click();
  await expect(page.getByRole("switch", { name: "Alert sounds" })).toHaveAttribute("aria-checked", "false");
  await fireAlert("t7", "Quiet alert");
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Alert from Training coach: Quiet alert");
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // Trying a sound still plays it.
  await page.getByRole("button", { name: "Alarm" }).click();
  await expect.poll(async () => (await alerts.seen()).tones.length).toBe(12);
});

/** An agent starts a timer that rings after `seconds`, or with `done` one that rang before the next snapshot. */
async function startTimer(topic: string, text: string, options: { seconds?: number; sound?: string; done?: boolean } = {}) {
  const query = new URLSearchParams({ topic, text, seconds: String(options.seconds ?? 5), sound: options.sound ?? "chime" });
  if (options.done) query.set("done", "1");
  const response = await fetch(`${MOCK}/timer?${query}`);
  expect(response.ok).toBe(true);
}

test("a timer counts down live, keeping its size, and Cancel ends it without a sound", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  await startTimer("t4", "Rest before set 3", { seconds: 75 });
  const card = page.getByRole("group", { name: "Timer" }).filter({ hasText: "Rest before set 3" });
  const readout = card.getByRole("timer");
  await expect(readout).toHaveText(/^1:1[45]$/);
  const size = (await card.boundingBox())!;
  const first = await readout.textContent();
  await expect.poll(() => readout.textContent(), { timeout: 4000 }).not.toBe(first);
  await expect(readout).toHaveText(/^1:1[0-4]$/);
  const ticked = (await card.boundingBox())!;
  expect([ticked.width, ticked.height]).toEqual([size.width, size.height]);
  await expect(card).toContainText("Rings at");
  await card.getByRole("button", { name: "Cancel" }).click();
  await expect(readout).toHaveText("Cancelled");
  await expect(card.getByRole("button", { name: "Cancel" })).toHaveCount(0);
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // A timer started in another chat is nothing new to read until it rings.
  await startTimer("t5", "Elsewhere", { seconds: 60 });
  await page.waitForTimeout(500);
  await expect(row(page, "Product photos").locator(".badge")).toHaveText("2");
  await expect(page.locator(".toast")).toHaveCount(0);
});

test("a timer that rings plays its sound once, and one that rang before a snapshot stays silent", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  await startTimer("t4", "Start set 4", { seconds: 2, sound: "alarm" });
  const card = page.getByRole("group", { name: "Timer" }).filter({ hasText: "Start set 4" });
  await expect(card.getByRole("timer")).toHaveText(/^0:0[12]$/);
  expect((await alerts.seen()).tones).toEqual([]);
  await expect(card.getByRole("timer")).toHaveText("Done", { timeout: 6000 });
  await expect(card).toContainText("Rang at");
  await expect.poll(async () => (await alerts.seen()).tones.length).toBe(12);
  await page.waitForTimeout(1500);
  expect((await alerts.seen()).tones.length).toBe(12);
  // Ringing while the tab is hidden, it notifies too.
  await alerts.hide(true);
  await startTimer("t4", "Rang in the background", { seconds: 1, sound: "ping" });
  await expect.poll(async () => (await alerts.seen()).notes).toEqual([{ title: "Checkout copy", body: "Rang in the background" }]);
  await alerts.hide(false);
  await alerts.clear();
  // A full refresh brings it in a snapshot.
  await startTimer("t4", "Rang while away", { done: true, sound: "bell" });
  await refresh(page);
  await expect(page.getByRole("group", { name: "Timer" }).filter({ hasText: "Rang while away" }).getByRole("timer")).toHaveText("Done");
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
});

/** Counts the page's `narrate` requests and lists the narration frames it receives, in order. */
function watchNarration(page: Page) {
  const seen = { sent: 0, received: [] as string[] };
  const parse = (payload: string | Buffer) => {
    try {
      return JSON.parse(typeof payload === "string" ? payload : inflateRawSync(payload).toString());
    } catch {
      return {};
    }
  };
  page.on("websocket", (ws) => {
    ws.on("framesent", ({ payload }) => {
      if (parse(payload).type === "narrate") seen.sent++;
    });
    ws.on("framereceived", ({ payload }) => {
      const frame = parse(payload);
      if (frame.type === "narration_part") seen.received.push(`part ${frame.index}`);
      if (frame.type === "narration_result") seen.received.push(frame.ok ? `done ${frame.parts}` : "failed");
    });
  });
  return seen;
}

/** Keeps every audio element the page plays, in the order each first plays. */
async function recordPlayback(page: Page) {
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play;
    const played: HTMLMediaElement[] = [];
    (window as unknown as { played: HTMLMediaElement[] }).played = played;
    HTMLMediaElement.prototype.play = function () {
      if (!played.includes(this)) played.push(this);
      return play.call(this);
    };
  });
  return () => page.evaluate(() => (window as unknown as { played: HTMLMediaElement[] }).played.map((a) => Math.round(a.duration * 10) / 10));
}

/** The reading's length on the listen bar: the time read plus the time left. */
async function listenLength(page: Page): Promise<number> {
  const times = await page.locator(".listen__scrub .num").allTextContents();
  return times.reduce((sum, time) => {
    const [minutes, seconds] = time.replace("-", "").split(":").map(Number);
    return sum + minutes * 60 + seconds;
  }, 0);
}

/** Whether the listen bar shows the pieces' own 6 seconds, give or take rounding. */
async function settledLength(page: Page): Promise<boolean> {
  const length = await listenLength(page);
  return length >= 5 && length <= 7;
}

test("listens to a reply as its pieces arrive, and replays it from this browser", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await expect(message.getByRole("status", { name: "Preparing to read aloud" })).toBeVisible();
  await expect(page.locator(".listen")).toContainText("Preparing the voice");
  // It plays the first piece while the rest are still coming, showing the server's estimate of the whole reading.
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  expect(narration.received).not.toContain("done 3");
  await expect(page.locator(".listen__scrub")).toBeVisible();
  expect(await listenLength(page)).toBeGreaterThanOrEqual(7);
  // Once all came, the length is the pieces' own, and they play one after another to the end.
  await expect.poll(() => narration.received, { intervals: [100] }).toContain("done 3");
  expect(await settledLength(page)).toBe(true);
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 12_000 });
  expect(narration.received).toEqual(["part 0", "part 1", "part 2", "done 3"]);
  expect(await played()).toEqual([1.5, 2, 2.5]);

  // A replay plays the kept pieces without asking the server, and skips across them.
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  await expect.poll(() => settledLength(page)).toBe(true);
  expect(narration.sent).toBe(1);
  await page.locator(".listen").getByRole("button", { name: "Forward 15 seconds" }).click();
  await expect(page.locator(".listen")).toHaveCount(0);
  expect(await played()).toEqual([1.5, 2, 2.5, 1.5, 2.5]);
});

test("waits for a piece that comes after the one before has ended, then reads on", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4", {}, { narration: 2500 });
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  // The first piece ends well before the second comes; the reading waits for it.
  await expect.poll(() => page.evaluate(() => (window as unknown as { played: HTMLMediaElement[] }).played[0]?.ended), { intervals: [100] }).toBe(true);
  expect(narration.received).toEqual(["part 0"]);
  await expect(page.locator(".listen")).toBeVisible();
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 15_000 });
  expect(narration.received).toEqual(["part 0", "part 1", "part 2", "done 3"]);
  expect(await played()).toEqual([1.5, 2, 2.5]);
});

test("skips no further than the audio that has come, and reads on when the next piece arrives", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4", {}, { narration: 2500 });
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await page.locator(".listen strong", { hasText: "Reading aloud" }).waitFor();
  // From the first piece the bar shows the server's 9-second estimate, not the 1.5 seconds that came.
  await expect(page.locator(".listen__scrub")).toBeVisible();
  const estimate = await listenLength(page);
  expect(estimate).toBeGreaterThanOrEqual(8);
  expect(estimate).toBeLessThanOrEqual(10);
  // Skipping past it waits at its end for the next piece.
  await page.locator(".listen").getByRole("button", { name: "Forward 15 seconds" }).click();
  await expect(page.locator(".listen__scrub .num").first()).toHaveText(/^0:0[12]$/);
  expect(narration.received).toEqual(["part 0"]);
  await expect.poll(() => narration.received).toEqual(["part 0", "part 1"]);
  await expect(page.locator(".listen")).toBeVisible();
  await expect.poll(() => narration.received, { intervals: [100] }).toContain("done 3");
  expect(await settledLength(page)).toBe(true);
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 15_000 });
  expect(await played()).toEqual([1.5, 2, 2.5]);
});

test("finishes reading the pieces that came when the voice service fails partway", async ({ page }) => {
  const narration = watchNarration(page);
  const played = await recordPlayback(page);
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/fail?request=narrate&after=1&message=${encodeURIComponent("The voice service failed")}`);
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await expect(page.locator(".listen__scrub")).toBeVisible();
  // The estimate gives way to the length of the one piece that came.
  await expect(page.locator(".listen__scrub .num").last()).toHaveText(/^-0:0[0-2]$/);
  await expect(page.locator(".listen")).toHaveCount(0, { timeout: 8000 });
  expect(narration.received).toEqual(["part 0", "failed"]);
  expect(await played()).toEqual([1.5]);
  // An incomplete reading is not kept: listening again asks the server.
  await message.hover();
  await message.getByRole("button", { name: "Listen" }).click();
  await expect(page.locator(".listen")).toBeVisible();
  await expect.poll(() => narration.sent).toBe(2);
  await page.locator(".listen").getByRole("button", { name: "Stop" }).click();
  await expect(page.locator(".listen")).toHaveCount(0);
});

test("talks to Master in voice mode from anywhere, and closes it", async ({ page }) => {
  await open(page, "#/tasks");
  await page.getByRole("button", { name: "Talk to Master" }).click();
  const panel = page.getByRole("region", { name: "Voice mode" }).or(page.locator(".voice-panel"));
  await expect(panel).toContainText("Master");
  await expect(panel.locator(".orb")).toBeVisible();
  await panel.getByRole("button", { name: "End voice mode" }).click();
  await expect(page.locator(".voice-panel")).toHaveCount(0);
  await page.keyboard.press("Alt+m");
  await expect(page.locator(".voice-panel")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".voice-panel")).toHaveCount(0);
});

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
  await expect(detail.locator(".runs")).toContainText("Webhook deploy");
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
  await expect(page.getByRole("option")).toContainText(/muxscope(Claude|Codex|Omp)/);
  await field.press("Enter");
  await expect(field).toHaveValue("Ask @Fix the HUD resize ");
  await field.pressSequentially("about @renew");
  await page.getByRole("option", { name: /Renew the domain/ }).click();
  await expect(field).toHaveValue("Ask @Fix the HUD resize about @Renew the domain ");
  await field.press("Enter");
  const sent = page.locator(".message", { hasText: "Muxscope references:" }).last();
  await expect(sent).toContainText("@Fix the HUD resize: Muxscope agent in project muxscope");
  await expect(sent).toContainText("conversation_key k-t2");
  await expect(sent).toContainText("@Renew the domain: personal hub task task-1 in project acme-art.shop");
});

/** Records the frames of the given types that the page sends. */
function sentFrames(page: Page, types: string[]) {
  const frames: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (types.includes(frame.type)) frames.push(frame);
      } catch {}
    }),
  );
  return frames;
}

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
  await expect(option("queue").locator(".command__source")).toHaveText("Muxscope");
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
  await expect(field).toHaveValue("/review ");
  await expect(field).toBeFocused();
  await expect(list).toHaveCount(0);
  // Tab completes the best match.
  await field.fill("/comp");
  await field.press("Tab");
  await expect(field).toHaveValue("/compact ");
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
  await expect(field).toHaveValue("/init ");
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
  await expect(field).toHaveValue("");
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
  await expect(field).toHaveValue("");
  await field.fill("/");
  await expect(list.getByRole("option", { name: /^\/diff\b/ })).toBeVisible();
  await row(page, "Checkout copy").click();
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await expect(field).toHaveValue("/");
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

test("hides exited agents until asked, and search still finds them", async ({ page }) => {
  await open(page);
  await expect(row(page, "Product photos")).toHaveCount(1);
  // Health check has ended already, the stopped machine's Watering plan, and billing's paused and failed declared agents.
  await expect(page.getByRole("button", { name: "Show 4 exited agents" })).toBeVisible();
  await fetch(`${MOCK}/exit?topic=t5`);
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
  await page.getByLabel("Search chats").fill("product");
  await expect(row(page, "Product photos")).toHaveCount(1);
});

test("opens a project with all its agents from its header", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/topics?group=g-shop&n=4`);
  const group = page.locator(".sidebar .group", { hasText: "acme-art.shop" });
  await expect(group.getByRole("link", { name: "See all 6 agents" })).toBeVisible();
  await expect(group.locator(".row")).toHaveCount(5);
  await page.locator(".project__toggle", { hasText: "acme-art.shop" }).click();
  await expect(page).toHaveURL(/#\/project\/acme-art\.shop$/);
  const screen = page.getByRole("main", { name: "acme-art.shop" });
  await expect(screen.locator(".screen__head h1")).toHaveText("acme-art.shop");
  await expect(screen.getByRole("region", { name: "Agents" }).locator(".row")).toHaveCount(6);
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
  const group = page.locator(".sidebar .group", { hasText: "acme-art.shop" });
  await expect(group.locator(".row")).toHaveCount(5);
  await page.getByLabel("Agents per project").selectOption("2");
  await expect(group.locator(".row")).toHaveCount(2);
  await expect(group.getByRole("link", { name: "See all 6 agents" })).toBeVisible();
  await page.reload();
  await expect(group.locator(".row")).toHaveCount(2);
  await page.getByLabel("Agents per project").selectOption("All");
  await expect(group.locator(".row")).toHaveCount(6);
  await expect(group.getByRole("link", { name: /See all/ })).toHaveCount(0);
});

test("recolors the app from Settings and keeps the choice", async ({ page }) => {
  await open(page, "#/settings");
  const accent = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--color-accent").trim());
  const original = await accent();
  await page.getByRole("radio", { name: "Teal" }).click();
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBe("teal");
  expect(await accent()).not.toBe(original);
  await page.reload();
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBe("teal");
  await page.getByLabel("Custom color").fill("#cc3366");
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBe("custom");
  await page.getByRole("radio", { name: "Default" }).click();
  expect(await page.evaluate(() => document.documentElement.dataset.accent)).toBeUndefined();
  expect(await accent()).toBe(original);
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
  await page.locator("input[type=file][accept='image/*']").setInputFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await page.locator("input[type=file][accept='image/*']").setInputFiles({ name: "b.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
  await expect(page.locator(".tray__item")).toHaveCount(2);
  await page.getByRole("button", { name: "Send" }).click();
  await expect(page.locator(".message--owner .images .tile")).toHaveCount(2);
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
  await expect(refused.getByLabel("Rejected")).toBeVisible();
  await refused.locator(".bubble").click({ button: "right", position: { x: 6, y: 6 } });
  await page.getByRole("menuitem", { name: "Send again" }).click();
  await expect(refused).toHaveCount(2);
  const again = refused.last();
  await expect(again.locator("img")).toBeVisible();
  await expect(again.getByLabel("Delivered")).toBeVisible();
  // The refused one stays as it was.
  await expect(refused.first().getByLabel("Rejected")).toBeVisible();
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
  await expect(page.locator(".queue-bar")).toContainText("1 queued");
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
  await expect(page.getByLabel("Message", { exact: true })).toHaveValue("old draft");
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
  await expect(page.locator(".toast")).toHaveText("That conversation is no longer in Muxscope’s history");
});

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

/** The arguments of each `agents` request of this action the page sends. */
function agentsSent(page: Page, action: string): Record<string, any>[] {
  const sent: Record<string, any>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === action) sent.push(frame.args ?? {});
      } catch {}
    }),
  );
  return sent;
}

/** Drags with the mouse from a point of the element (fractions of its box) by an offset, in steps. */
async function dragBy(page: Page, target: ReturnType<Page["locator"]>, dx: number, dy: number, at = { x: 0.3, y: 0.5 }) {
  const box = (await target.boundingBox())!;
  const x = box.x + box.width * at.x;
  const y = box.y + box.height * at.y;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + dx / 2, y + dy / 2, { steps: 4 });
  await page.mouse.move(x + dx, y + dy, { steps: 4 });
  await page.mouse.up();
}

const frameBox = async (page: Page, project: string) => (await page.locator(`.canvas-frame[data-project="${project}"]`).boundingBox())!;
const zoomText = (page: Page) => page.locator(".canvas__zoom");

test("draws each project's frame in its color with its agents' windows, live screens, a tree under the Master's, and lines to the agents they launched", async ({ page }) => {
  await open(page, "#/", terminalView);
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.locator(".canvas-frame")).toHaveCount(6);
  for (const label of ["hub: Ready", "muxscope: Needs you", "acme-art.shop: Ready", "dot: Working", "peak-coach: Ready", "groceries: Ready"]) await expect(overview.getByRole("group", { name: label })).toBeVisible();
  // Every live agent, and the ended one that started Release notes.
  await expect(overview.locator(".canvas-window")).toHaveCount(11);
  // Each project has its own color, on its frame's leading edge; its state is the dot in its header.
  await expect(overview.getByRole("group", { name: "muxscope: Needs you" }).locator(".canvas-label__dot")).toHaveClass(/is-attention/);
  await expect(overview.getByRole("group", { name: "dot: Working" }).locator(".canvas-label__dot")).toHaveClass(/is-running/);
  const colors = await overview.locator(".canvas-frame").evaluateAll((frames) => frames.map((f) => getComputedStyle(f).borderLeftColor));
  expect(new Set(colors).size).toBe(6);
  // The Master's project is on top, the others in a row beneath it, each joined to it by a grey hairline, as the launch lines are.
  const hub = await frameBox(page, "hub");
  const children = ["acme-art.shop", "dot", "groceries", "muxscope", "peak-coach"];
  for (const project of children) expect((await frameBox(page, project)).y).toBeGreaterThan(hub.y + hub.height);
  await expect(overview.locator("[data-tree]")).toHaveCount(5);
  const lineColor = await overview.locator('[data-edge="k-master>k-t1"] path').evaluate((path) => getComputedStyle(path).stroke);
  for (const project of children) await expect(overview.locator(`[data-tree="hub>${project}"]`)).toHaveCSS("stroke", lineColor);
  // Master's lines run to the agents it launched in other frames, and one from an agent to its own.
  for (const edge of ["k-master>k-t1", "k-master>k-t4", "k-master>k-t7", "k-t1>k-t6", "k-t1>proc-b1-48211-7731"]) await expect(overview.locator(`[data-edge="${edge}"]`)).toHaveCount(1);
  // Zoomed out to fit, they keep their size on screen: 1-pixel hairlines, with 5-pixel dots at their ends.
  const onScreen = (edge: string) =>
    overview.locator(`[data-edge="${edge}"]`).evaluate((line) => {
      const zoom = new DOMMatrix(getComputedStyle(line.closest(".canvas__board")!).transform).a;
      return { zoom, stroke: parseFloat(getComputedStyle(line.querySelector("path")!).strokeWidth) * zoom, dot: line.querySelector("circle")!.getBoundingClientRect().width };
    });
  const fitted = await onScreen("k-master>k-t1");
  expect(fitted.zoom).toBeLessThan(0.5);
  expect(fitted.stroke).toBeCloseTo(1, 1);
  expect(fitted.dot).toBeCloseTo(5, 0);
  // Each window's title bar names its agent and provider; its body is the terminal, in color.
  const hud = canvasWindow(page, "Fix the HUD resize");
  await expect(hud.locator(".canvas-window__provider")).toHaveAccessibleName("Codex");
  const screen = hud.getByLabel("Terminal screen");
  await expect(screen).toContainText("Where should the HUD anchor?");
  await expect(screen.locator("span", { hasText: "41 insertions(+)" })).toHaveCSS("color", "rgb(111, 200, 132)");
  // An agent without a chat has no screen to read.
  await expect(canvasWindow(page, "aider")).toContainText("no chat yet");
  // Selecting a window lights its lines.
  await canvasWindow(page, "Web client parity").locator(".canvas-window__body").click();
  await expect(canvasWindow(page, "Web client parity")).toHaveClass(/is-selected/);
  await expect(overview.locator('[data-edge="k-master>k-t1"]')).toHaveClass(/is-selected/);
  await expect(overview.locator('[data-edge="k-master>k-t4"]')).not.toHaveClass(/is-selected/);
  const lit = await onScreen("k-master>k-t1");
  expect(lit.stroke).toBeCloseTo(1.5, 1);
  expect(lit.dot).toBeCloseTo(6, 0);
  // A click on the board lets go of it.
  const board = (await overview.locator(".canvas__viewport").boundingBox())!;
  await page.mouse.click(board.x + 20, board.y + board.height / 2);
  await expect(overview.locator(".canvas-window.is-selected")).toHaveCount(0);
});

test("dragging a window by its title bar saves the move, and its frame grows", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", terminalView);
  // Measured once the board shows, fitted, not while it is laid out hidden.
  await expect(page.locator(".canvas__board")).toHaveAttribute("style", /transform/);
  const before = await frameBox(page, "acme-art.shop");
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 0, 140);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].moves).toHaveLength(1);
  expect(moves[0].moves[0]).toMatchObject({ key: "k-t4", x: 2 });
  expect(moves[0].moves[0].y).toBeGreaterThan(41 + 15);
  await expect.poll(async () => (await frameBox(page, "acme-art.shop")).height).toBeGreaterThan(before.height + 100);
  // The board read after the move keeps it where it was dropped.
  await page.waitForTimeout(1200);
  expect((await frameBox(page, "acme-art.shop")).height).toBeGreaterThan(before.height + 100);
  // A drag that goes nowhere saves nothing.
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 1, 1);
  await page.waitForTimeout(500);
  expect(moves).toHaveLength(1);
});

test("dragging a frame by its header moves all its windows together, and its line to the frame above follows", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", terminalView);
  const window = canvasWindow(page, "Release notes");
  const was = (await window.boundingBox())!;
  // Where each of its windows is, in cells, as the board draws them.
  const start: Record<string, [number, number]> = Object.fromEntries(
    await page
      .locator('.canvas-window[data-window^="k-t"], .canvas-note')
      .evaluateAll((all) => all.map((el) => [(el as HTMLElement).dataset.window ?? (el as HTMLElement).dataset.note!, [parseFloat((el as HTMLElement).style.left) / 8, parseFloat((el as HTMLElement).style.top) / 16]])),
  );
  const line = page.locator('[data-tree="hub>muxscope"]');
  const lineWas = (await line.boundingBox())!;
  // While it is dragged, its line follows it.
  const header = (await page.getByRole("group", { name: "muxscope: Needs you" }).boundingBox())!;
  await page.mouse.move(header.x + header.width / 2, header.y + header.height / 2);
  await page.mouse.down();
  await page.mouse.move(header.x + header.width / 2 + 160, header.y + header.height / 2, { steps: 8 });
  await expect.poll(async () => (await line.boundingBox())!.width).toBeGreaterThan(lineWas.width + 120);
  expect(moves).toHaveLength(0);
  await page.mouse.up();
  await expect.poll(() => moves.length).toBe(1);
  const sent = moves[0].moves as { key: string; x: number; y: number }[];
  // Its ended window and its schedule's note move with the rest.
  expect(sent.map((m) => m.key).sort()).toEqual(["k-t1", "k-t2", "k-t3", "k-t6", "k-t8", "note:daily-health-check:muxscope"]);
  const shift = sent[0].x - start[sent[0].key][0];
  expect(shift).toBeGreaterThan(20);
  for (const m of sent) expect([m.x - start[m.key][0], m.y]).toEqual([shift, start[m.key][1]]);
  await expect.poll(async () => (await window.boundingBox())!.x).toBeGreaterThan(was.x + 120);
});

test("tidies the board, and undoes and redoes the owner's moves", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  const tidies = agentsSent(page, "canvas_tidy");
  await open(page, "#/", terminalView);
  const ratio = async () => {
    const box = await frameBox(page, "acme-art.shop");
    return box.width / box.height;
  };
  const tidy = await ratio();
  await expect(page.getByRole("button", { name: "Undo move" })).toBeDisabled();
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 0, 140);
  await expect.poll(() => moves.length).toBe(1);
  const dropped = moves[0].moves[0].y;
  await expect.poll(ratio).toBeLessThan(tidy - 0.5);
  await page.getByRole("button", { name: "Tidy" }).click();
  await page.getByRole("dialog", { name: "Tidy the board?" }).getByRole("button", { name: "Tidy" }).click();
  await expect.poll(() => tidies.length).toBe(1);
  await expect.poll(ratio).toBeCloseTo(tidy, 1);
  // Undo puts back what the tidy moved, redo tidies it again, and the keyboard does the same.
  await page.getByRole("button", { name: "Undo move" }).click();
  await expect.poll(() => moves.length).toBe(2);
  expect(moves[1].moves).toEqual([{ key: "k-t4", x: 2, y: dropped }]);
  await expect.poll(ratio).toBeLessThan(tidy - 0.5);
  await page.getByRole("button", { name: "Redo move" }).click();
  await expect.poll(() => moves.length).toBe(3);
  expect(moves[2].moves).toEqual([{ key: "k-t4", x: 2, y: 41 }]);
  await expect(page.getByRole("button", { name: "Redo move" })).toBeDisabled();
  await page.keyboard.press("Control+z");
  await expect.poll(() => moves.length).toBe(4);
  expect(moves[3].moves).toEqual([{ key: "k-t4", x: 2, y: dropped }]);
  await page.keyboard.press("Control+Shift+z");
  await expect.poll(() => moves.length).toBe(5);
  expect(moves[4].moves).toEqual([{ key: "k-t4", x: 2, y: 41 }]);
});

test("zooms with its buttons and the wheel, fits everything, and pans with the wheel and the minimap", async ({ page }) => {
  await open(page);
  const fitted = Number((await zoomText(page).textContent())!.replace("%", ""));
  expect(fitted).toBeGreaterThan(10);
  expect(fitted).toBeLessThan(100);
  const shown = async () => Number((await zoomText(page).textContent())!.replace("%", ""));
  await page.getByRole("button", { name: "Zoom in" }).click();
  await expect.poll(async () => Math.abs((await shown()) - fitted * 1.25)).toBeLessThanOrEqual(1);
  await page.getByRole("button", { name: "Zoom out" }).click();
  await page.getByRole("button", { name: "Zoom out" }).click();
  await expect.poll(async () => Math.abs((await shown()) - fitted / 1.25)).toBeLessThanOrEqual(1);
  await zoomText(page).click();
  await expect(zoomText(page)).toHaveText("100%");
  await page.getByRole("button", { name: "Fit all" }).click();
  await expect(zoomText(page)).toHaveText(`${fitted}%`);
  // Ctrl and the wheel zoom around the pointer: the point under it stays put.
  const master = canvasWindow(page, "Master");
  const at = (await master.boundingBox())!;
  await page.mouse.move(at.x + 10, at.y + 10);
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -100);
  await page.keyboard.up("Control");
  await expect.poll(shown).toBeGreaterThan(fitted);
  const zoomed = (await master.boundingBox())!;
  expect(Math.abs(zoomed.x - at.x)).toBeLessThan(12);
  expect(zoomed.width).toBeGreaterThan(at.width * 1.2);
  // The wheel alone pans.
  await page.mouse.wheel(0, 200);
  await expect.poll(async () => (await master.boundingBox())!.y).toBeLessThan(zoomed.y - 150);
  // The minimap moves the view to the point clicked.
  await page.getByRole("button", { name: "Fit all" }).click();
  const fit = (await master.boundingBox())!;
  const map = (await page.getByRole("group", { name: "Minimap" }).boundingBox())!;
  await page.mouse.click(map.x + map.width - 12, map.y + map.height - 12);
  await expect.poll(async () => (await master.boundingBox())!.x).toBeLessThan(fit.x - 100);
  expect((await master.boundingBox())!.y).toBeLessThan(fit.y);
  // And the view stays for this browser.
  const kept = (await master.boundingBox())!;
  await page.waitForTimeout(400);
  await page.reload();
  await expect.poll(async () => (await master.boundingBox())?.x).toBeCloseTo(kept.x, -1);
});

test("a window's screen updates live, and only windows in view are read", async ({ page }) => {
  const reads = agentsSent(page, "screens");
  await open(page, "#/", terminalView);
  const screen = canvasWindow(page, "Checkout copy").getByLabel("Terminal screen");
  await expect(screen).toContainText("Bash(bun run test)");
  await fetch(`${MOCK}/screen?topic=t4&line=${encodeURIComponent("screen-needle-31c")}`);
  await expect(screen).toContainText("screen-needle-31c", { timeout: 5000 });
  // A running agent's screen moves on by itself.
  const running = canvasWindow(page, "Web client parity").getByLabel("Terminal screen");
  const shown = await running.textContent();
  await expect.poll(() => running.textContent()).not.toBe(shown);
  // Each read sends back the hash it holds, never more than 24 chats, and none without a terminal.
  const later = reads.at(-1)!.topics as { topic: string; hash?: string }[];
  expect(later.length).toBeLessThanOrEqual(24);
  expect(later.find((t) => t.topic === "t4")?.hash).toBeTruthy();
  expect(later.map((t) => t.topic)).not.toContain("t5");
  // Zoomed in on the Master, at the top, the windows out of view below and beside it are not read.
  await open(page, "#/", { ...terminalView, canvasView: JSON.stringify({ x: -2150, y: 400, zoom: 1 }) });
  const count = reads.length;
  await expect.poll(() => reads.length).toBeGreaterThan(count + 1);
  const topics = (reads.at(-1)!.topics as { topic: string }[]).map((t) => t.topic);
  expect(topics).toContain("master");
  expect(topics).not.toContain("t3");
  expect(topics).not.toContain("t7");
});

test("the selected window's prompt box sends to its chat the usual way", async ({ page }) => {
  await open(page);
  await canvasWindow(page, "Checkout copy").locator(".canvas-window__body").click();
  const prompt = page.getByRole("group", { name: "Prompt Checkout copy" });
  await expect(prompt).toContainText("Ready");
  await prompt.getByLabel("Message", { exact: true }).fill("Shorter, please");
  await page.keyboard.press("Enter");
  await expect(prompt.locator(".receipt")).toHaveText("Read");
  await expect(prompt.getByLabel("Message", { exact: true })).toHaveValue("");
  // The turn shows on the window, and the prompt is in the chat.
  await expect(canvasWindow(page, "Checkout copy").locator(".canvas-window__bar .state-dot.tone-live")).toBeVisible();
  await expect(prompt).toContainText("Running");
  await prompt.getByRole("link", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator(".message--owner", { hasText: "Shorter, please" })).toBeVisible();
  // An agent without a chat takes no prompt from here.
  await page.goto("/#/");
  await canvasWindow(page, "aider").locator(".canvas-window__body").click();
  const none = page.getByRole("group", { name: "Prompt aider" });
  await expect(none).toContainText("no chat yet");
  await expect(none.getByLabel("Message", { exact: true })).toHaveCount(0);
});

test("double-clicking a window opens its chat, and a frame's header its project", async ({ page }) => {
  await open(page);
  // Not from a dialog the window's menu opened.
  await canvasWindow(page, "Training coach").getByRole("button", { name: "Actions for Training coach" }).click();
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  await page.getByRole("dialog").getByRole("heading", { name: "Training coach" }).dblclick();
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  await expect(page).not.toHaveURL(/#\/topic\//);
  await canvasWindow(page, "Training coach").locator(".canvas-window__body").dblclick();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await expect(page.getByRole("main", { name: "Training coach" })).toBeVisible();
  await page.getByRole("button", { name: "Overview" }).click();
  await page.getByRole("group", { name: "acme-art.shop: Ready" }).dblclick();
  await expect(page).toHaveURL(/#\/project\/acme-art\.shop$/);
});

/** The board with Checkout copy's window near the top left at half size, so a menu opened on it has room to show where it opened. */
const nearTop = { canvasView: JSON.stringify({ x: 100, y: -178, zoom: 0.5 }) };
const menuLayer = (page: Page) => page.locator(".menu-layer");
/** Waits for Chat view windows to take their chats' heights, which the board reads back once and lays out again. */
const sized = (page: Page) => expect.poll(() => page.locator('[data-window="k-t4"]').evaluate((el) => parseFloat((el as HTMLElement).style.height))).toBeGreaterThan(24 * 16);
const middle = (box: { x: number; y: number; width: number; height: number }) => ({ x: box.x + box.width / 2, y: box.y + box.height / 2 });
/** Checkout copy's window menu: its chat and a voice note first, then its chat's actions in their order. */
const WINDOW_MENU = ["Open chat", "Voice note", "Interrupt", "Pin", "Mute", "Keep", "Mark as read", "Check status", "Usage & Context", "View terminal", "Voice mode", "Rename", "Change picture…", "Stop agent", "Delete agent and chat"];
/** A menu opened where the pointer was: pointer events come in whole pixels. */
async function expectMenuAt(page: Page, at: { x: number; y: number }) {
  const layer = (await menuLayer(page).boundingBox())!;
  expect(Math.abs(layer.x - at.x)).toBeLessThanOrEqual(1);
  expect(Math.abs(layer.y - at.y)).toBeLessThanOrEqual(1);
}

test("right-clicking a window, its title bar or its screen, opens its actions menu at the pointer and selects it", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  // Near the top of its screen: the window is as tall as its whole reply.
  const top = (await window.locator(".canvas-window__body").boundingBox())!;
  const at = { x: top.x + top.width / 2, y: top.y + 40 };
  await page.mouse.click(at.x, at.y, { button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await expect(window).toHaveClass(/is-selected/);
  // The ⋯ button's own menu: its chat and a voice note first, then Interrupt, waiting for a turn, and the chat's actions with their confirmations.
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await expect(page.getByRole("dialog").getByRole("heading", { name: /Stop/ })).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await expect(window).toBeVisible();
  // The title bar too, with the menu at the pointer.
  const title = middle((await window.locator(".canvas-window__title").boundingBox())!);
  await page.mouse.click(title.x, title.y, { button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, title);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  // Another window's right-click selects that one, with its own menu.
  const photos = canvasWindow(page, "Product photos");
  const other = middle((await photos.locator(".canvas-window__body").boundingBox())!);
  await page.mouse.click(other.x, other.y, { button: "right" });
  await expect(photos).toHaveClass(/is-selected/);
  await expect(window).not.toHaveClass(/is-selected/);
  await expectMenuAt(page, other);
  await expect(page.getByRole("menuitem", { name: "Delete agent and chat" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  // The empty board shows nothing new; a frame's header offers its colors instead.
  const board = (await page.locator(".canvas__viewport").boundingBox())!;
  await page.mouse.click(board.x + board.width - 400, board.y + 40, { button: "right" });
  await page.waitForTimeout(300);
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("holding a press on a window opens its menu there, and the press neither drags, selects by click, nor opens the chat", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  const was = (await window.boundingBox())!;
  // Held on the title bar, which otherwise drags the window.
  const at = middle((await window.locator(".canvas-window__title").boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.waitForTimeout(250);
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await expect(window).toHaveClass(/is-selected/);
  // Moving and letting go after the hold moves nothing; the menu stays.
  await page.mouse.move(at.x + 160, at.y + 120, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(400);
  await expect(page.getByRole("menu")).toBeVisible();
  expect(moves).toHaveLength(0);
  expect((await window.boundingBox())!.y).toBeCloseTo(was.y, 0);
  await page.keyboard.press("Escape");
  // Held on its screen, as the second press of a double click, and let go on the window off the menu:
  // the menu opens, the chat does not, and the board stays put.
  const body = middle((await window.locator(".canvas-window__body").boundingBox())!);
  await page.mouse.click(body.x, body.y);
  await page.mouse.down({ clickCount: 2 });
  await expect(page.getByRole("menu")).toBeVisible();
  await page.mouse.move(body.x - 40, body.y - 20, { steps: 3 });
  await page.mouse.up({ clickCount: 2 });
  await page.waitForTimeout(400);
  await expect(page).not.toHaveURL(/#\/topic\//);
  await expect(page.getByRole("menu")).toBeVisible();
  expect((await window.boundingBox())!.x).toBeCloseTo(was.x, 0);
});

test("a press that moves before it is held still drags, and opens no menu", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  const at = middle((await window.locator(".canvas-window__title").boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + 40, at.y + 60, { steps: 4 });
  // Kept down well past the hold, after it moved.
  await page.waitForTimeout(800);
  await page.mouse.up();
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].moves[0]).toMatchObject({ key: "k-t4" });
  expect(moves[0].moves[0].y).toBeGreaterThan(41);
  await expect(page.getByRole("menu")).toHaveCount(0);
  // Panning from a window's screen the same way moves the view, not the window, and opens nothing either.
  const body = middle((await window.locator(".canvas-window__body").boundingBox())!);
  const before = (await window.boundingBox())!;
  await page.mouse.move(body.x, body.y);
  await page.mouse.down();
  await page.mouse.move(body.x + 80, body.y, { steps: 4 });
  await page.waitForTimeout(800);
  await page.mouse.up();
  await expect.poll(async () => (await window.boundingBox())!.x).toBeGreaterThan(before.x + 60);
  await expect(page.getByRole("menu")).toHaveCount(0);
  expect(moves).toHaveLength(1);
});

test("the menu key and Shift+F10 open the selected window's menu below its ⋯ button", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  // With no window selected they open nothing.
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menu")).toHaveCount(0);
  const window = canvasWindow(page, "Checkout copy");
  await window.locator(".canvas-window__body").click();
  await expect(window).toHaveClass(/is-selected/);
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menu")).toBeVisible();
  const more = (await window.getByRole("button", { name: "Actions for Checkout copy" }).boundingBox())!;
  const layer = (await menuLayer(page).boundingBox())!;
  expect(layer.y).toBeCloseTo(more.y + more.height + 6, 0);
  expect(layer.x).toBeCloseTo(more.x + more.width - 220, 0);
  // It takes the keyboard, as the ⋯ button's does.
  await expect(page.getByRole("menuitem", { name: "Open chat" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await page.keyboard.press("ContextMenu");
  await expect(page.getByRole("menu")).toBeVisible();
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
});

test("holding a press on a chat row or an overview agent opens its actions without opening the chat", async ({ page }) => {
  await open(page);
  // Let go off the menu, back on the row's link.
  const hold = async (target: ReturnType<Page["locator"]>) => {
    const at = middle((await target.boundingBox())!);
    await page.mouse.move(at.x, at.y);
    await page.mouse.down();
    await expect(page.getByRole("menu")).toBeVisible();
    await page.mouse.move(at.x - 20, at.y - 6, { steps: 3 });
    await page.mouse.up();
    await page.waitForTimeout(300);
    return at;
  };
  await expectMenuAt(page, await hold(row(page, "Master").locator(".row__title")));
  await expect(page.getByRole("menuitem", { name: "Send voice note" })).toBeVisible();
  await expect(page).not.toHaveURL(/#\/topic\//);
  await page.keyboard.press("Escape");
  // A quick click still opens the chat.
  await row(page, "Master").locator(".row__title").click();
  await expect(page).toHaveURL(/#\/topic\/master$/);
  await page.getByRole("button", { name: "Overview" }).click();
  const needs = page.getByRole("complementary", { name: "Overview panel" }).getByRole("region", { name: "Needs you" });
  await hold(needs.locator(".overview__link").first());
  await expect(page.getByRole("menuitem", { name: "Send voice note" })).toBeVisible();
  await expect(page).not.toHaveURL(/#\/topic\//);
});

test("no swipe goes back or forward over the board, which pans instead, and other screens keep the browser's", async ({ page }) => {
  await open(page);
  const viewport = page.locator(".canvas__viewport");
  await expect(viewport).toHaveCSS("touch-action", "none");
  for (const target of [viewport, page.locator("html"), page.locator("body")]) {
    await expect(target).toHaveCSS("overscroll-behavior-x", "none");
    await expect(target).toHaveCSS("overscroll-behavior-y", "none");
  }
  // A sideways wheel or trackpad swipe is never the browser's, over the board or its toolbar; an upward one over the toolbar is.
  await expect(page.getByRole("toolbar", { name: "Canvas" })).toBeVisible();
  const prevented = await page.evaluate(() =>
    [
      [".canvas__viewport", 80, 0],
      [".canvas__toolbar", -80, 4],
      [".canvas__toolbar", 0, 80],
    ].map(([selector, deltaX, deltaY]) => !document.querySelector(selector as string)!.dispatchEvent(new WheelEvent("wheel", { deltaX: deltaX as number, deltaY: deltaY as number, bubbles: true, cancelable: true }))),
  );
  expect(prevented).toEqual([true, true, false]);
  // Over the board it pans.
  const master = canvasWindow(page, "Master");
  const before = (await master.boundingBox())!;
  const board = (await viewport.boundingBox())!;
  await page.mouse.move(board.x + 40, board.y + board.height / 2);
  await page.mouse.wheel(-240, 0);
  await expect.poll(async () => (await master.boundingBox())!.x).toBeGreaterThan(before.x + 150);
  // Another screen keeps the page's own overscroll.
  await row(page, "Checkout copy").click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator("html")).toHaveCSS("overscroll-behavior-x", "auto");
  await expect(page.locator("body")).toHaveCSS("overscroll-behavior-x", "auto");
});

/** Where the board is on screen: the offset of its origin. */
const camera = (page: Page) =>
  page.locator(".canvas__board").evaluate((board) => {
    const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec((board as HTMLElement).style.transform)!;
    return { x: Number(m[1]), y: Number(m[2]) };
  });
/** Waits for the board to have moved this far from where it was, to a pixel or so. */
const movedBy = (page: Page, from: { x: number; y: number }, dx: number, dy: number) =>
  expect
    .poll(async () => {
      const now = await camera(page);
      return Math.max(Math.abs(now.x - from.x - dx), Math.abs(now.y - from.y - dy));
    })
    .toBeLessThanOrEqual(1.5);
/** The board's offset every frame for `ms` milliseconds, timed in the page. */
const track = (page: Page, ms: number) =>
  page.evaluate(
    (ms) =>
      new Promise<{ t: number; x: number; y: number }[]>((resolve) => {
        const board = document.querySelector<HTMLElement>(".canvas__board")!;
        const path: { t: number; x: number; y: number }[] = [];
        const start = performance.now();
        const frame = (now: number) => {
          const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec(board.style.transform)!;
          path.push({ t: now - start, x: Number(m[1]), y: Number(m[2]) });
          if (now - start < ms) requestAnimationFrame(frame);
          else resolve(path);
        };
        requestAnimationFrame(frame);
      }),
    ms,
  );
/** Drags a finger from a point by an offset in ten moves; held still for `still` milliseconds before it lifts, it lets go of no speed. */
async function swipe(page: Page, from: { x: number; y: number }, dx: number, dy: number, still = 0) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [from] });
  for (let i = 1; i <= 10; i++) {
    await page.waitForTimeout(16);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: from.x + (dx * i) / 10, y: from.y + (dy * i) / 10 }] });
  }
  if (still) await page.waitForTimeout(still);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
}

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true });

  test("a drag that starts in a window's chat or terminal pans the board, by mouse or finger, and a tap there still selects it", async ({ page }) => {
    const moves = agentsSent(page, "canvas_move");
    for (const mode of ["chat", "terminal"] as const) {
      await open(page, "#/", { ...nearTop, canvasMode: JSON.stringify(mode) });
      const window = canvasWindow(page, "Checkout copy");
      // On the reply's text in its chat, or on its terminal's screen.
      const inside = mode === "chat" ? window.locator(".glance .message--agent p").first() : window.getByLabel("Terminal screen");
      if (mode === "chat") await sized(page);
      await expect(inside).toBeVisible();
      // The mouse drags the board, not the window, and selects no text on the way.
      let before = await camera(page);
      await dragBy(page, inside, 120, -60, { x: 0.5, y: 0.5 });
      await movedBy(page, before, 120, -60);
      expect(await page.evaluate(() => getSelection()?.toString() ?? "")).toBe("");
      // So does a finger, the whole way: the window takes none of it.
      before = await camera(page);
      await swipe(page, middle((await inside.boundingBox())!), -150, 90, 150);
      await movedBy(page, before, -150, 90);
      await expect(page.getByRole("menu")).toHaveCount(0);
      await expect(window).not.toHaveClass(/is-selected/);
      // A tap there still selects it, and shows nothing over it.
      await page.waitForTimeout(400);
      const at = middle((await inside.boundingBox())!);
      await page.touchscreen.tap(at.x, at.y);
      await expect(window).toHaveClass(/is-selected/);
      await expect(window.getByRole("button", { name: "Open chat" })).toHaveCount(0);
      await expect(page.getByRole("menu")).toHaveCount(0);
    }
    expect(moves).toHaveLength(0);
  });

  test("a finger held on a window's chat opens its menu there, its chat and a voice note first, and lifting it opens nothing", async ({ page }) => {
    await open(page, "#/", nearTop);
    await sized(page);
    const window = canvasWindow(page, "Checkout copy");
    const at = middle((await window.locator(".glance .message--agent p").first().boundingBox())!);
    const finger = { x: Math.round(at.x), y: Math.round(at.y) };
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [finger] });
    await expect(page.getByRole("menu")).toBeVisible();
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await cdp.detach();
    await expectMenuAt(page, finger);
    await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
    await expect(window).toHaveClass(/is-selected/);
    await page.waitForTimeout(400);
    await expect(page.getByRole("menu")).toBeVisible();
    await expect(page).toHaveURL(/#\/$/);
    // Its Voice note records one for it, there on the board.
    await page.getByRole("menuitem", { name: "Voice note" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("status", { name: "Recording" })).toBeVisible();
    await expect(dialog).toContainText("Checkout copy");
    await dialog.getByRole("button", { name: "Delete" }).click();
    await expect(page.locator("dialog[open]")).toHaveCount(0);
    await expect(page).toHaveURL(/#\/$/);
  });

  test("a flick glides on, slowing down, until a press or the wheel stops it; the press that stops it selects nothing", async ({ page }) => {
    await open(page, "#/", nearTop);
    await sized(page);
    const window = canvasWindow(page, "Checkout copy");
    const body = window.locator(".canvas-window__body");
    // Flicked up from the window's chat, the board goes on after the finger lifts, ever slower, then stops.
    const x = middle((await body.boundingBox())!).x;
    let before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    const path = await track(page, 2600);
    const at = (t: number) => path.find((p) => p.t >= t) ?? path.at(-1)!;
    const speed = (from: number, to: number) => (at(from).y - at(to).y) / (at(to).t - at(from).t);
    expect(path[0].y).toBeLessThanOrEqual(before.y - 298.5);
    expect(speed(0, 100)).toBeGreaterThan(0.2);
    expect(speed(300, 400)).toBeLessThan(speed(0, 100));
    expect(speed(600, 700)).toBeLessThan(speed(300, 400));
    expect(path.at(-1)!.y).toBeLessThan(path[0].y - 100);
    expect(path.at(-1)!.x).toBe(before.x);
    const ended = await camera(page);
    await page.waitForTimeout(200);
    expect(await camera(page)).toEqual(ended);

    // Flicked again, a tap on the window stops it there, and only stops it.
    await open(page, "#/", nearTop);
    await sized(page);
    before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.waitForTimeout(80);
    const box = (await body.boundingBox())!;
    const tap = { x, y: (Math.max(box.y, 0) + Math.min(box.y + box.height, 1000)) / 2 };
    await page.touchscreen.tap(tap.x, tap.y);
    const stopped = await camera(page);
    expect(stopped.y).toBeLessThan(before.y - 300);
    await page.waitForTimeout(300);
    expect(await camera(page)).toEqual(stopped);
    expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-window]")?.dataset.window, tap)).toBe("k-t4");
    await expect(window).not.toHaveClass(/is-selected/);
    // Once still, a tap selects as ever.
    await page.touchscreen.tap(tap.x, tap.y);
    await expect(window).toHaveClass(/is-selected/);

    // While it glides, the wheel takes over.
    await open(page, "#/", nearTop);
    await sized(page);
    before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.mouse.move(x, 300);
    await page.mouse.wheel(0, 20);
    await page.waitForTimeout(100);
    const wheeled = await camera(page);
    await page.waitForTimeout(300);
    expect(await camera(page)).toEqual(wheeled);
    expect(wheeled.y).toBeLessThan(before.y - 300);
    // And the toolbar's buttons act at once, stopping it too. (Chrome itself drops the click of a tap
    // that ends a finger's flick, wherever it lands, so the mouse presses this one.)
    const zoom = await zoomText(page).textContent();
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.getByRole("button", { name: "Zoom in" }).click();
    await expect(zoomText(page)).not.toHaveText(zoom!);
    const zoomed = await camera(page);
    await page.waitForTimeout(300);
    expect(await camera(page)).toEqual(zoomed);
  });

  test("a mouse's drag stops where it is let go, and with reduced motion so does a flick", async ({ page }) => {
    await open(page, "#/", nearTop);
    await sized(page);
    const x = middle((await canvasWindow(page, "Checkout copy").locator(".canvas-window__body").boundingBox())!).x;
    let before = await camera(page);
    await page.mouse.move(x, 300);
    await page.mouse.down();
    await page.mouse.move(x, 560, { steps: 4 });
    await page.mouse.up();
    await movedBy(page, before, 0, 260);
    await page.waitForTimeout(300);
    await movedBy(page, before, 0, 260);
    await page.emulateMedia({ reducedMotion: "reduce" });
    before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.waitForTimeout(400);
    await movedBy(page, before, 0, -300);
  });
});

test("windows show their chats by default, as the chat shows them, and never read terminal screens", async ({ page }) => {
  const reads = agentsSent(page, "screens");
  await open(page);
  await expect(page.getByRole("radio", { name: "Chat", exact: true })).toHaveAttribute("aria-checked", "true");
  // A running agent: the owner's newest message, the agent's newest thinking, and its working line with the call in flight.
  const parity = canvasWindow(page, "Web client parity");
  await expect(parity.locator(".glance .message--owner")).toContainText("Looks good. Keep going and show me the chat first.");
  const now = parity.locator(".glance .message--agent");
  await expect(now.locator(".thinking")).toContainText("The recorder already keeps the selected row");
  await expect(parity.locator(".glance .working__label")).toHaveText("Working");
  await expect(parity.locator(".glance .working__tool")).toContainText("Bash");
  // A finished reply under the owner's voice note.
  const checkout = canvasWindow(page, "Checkout copy");
  await expect(checkout.locator(".glance .message--owner")).toContainText("Make the checkout copy shorter and friendlier.");
  await expect(checkout.locator(".glance .message--owner .audio")).toHaveCount(1);
  await expect(checkout.locator(".glance .message--agent")).toContainText("Copy audit");
  await expect(checkout.locator(".glance .working")).toHaveCount(0);
  // A question waits to be answered in the chat; nothing in a window can be pressed.
  const hud = canvasWindow(page, "Fix the HUD resize");
  await expect(hud.locator(".glance .message--agent")).toContainText("Where should the HUD anchor?");
  await expect(hud.locator(".glance")).toHaveAttribute("inert", "");
  await expect(canvasWindow(page, "Resumed audit").locator(".glance")).toContainText("Starting…");
  // An agent without a chat shows what it can either way.
  await expect(canvasWindow(page, "aider")).toContainText("no chat yet");
  // No screen is read while chats show.
  await page.waitForTimeout(2500);
  expect(reads).toHaveLength(0);
  // With thinking hidden, the newest thing it said shows instead.
  await page.goto("/#/settings");
  await page.getByRole("switch", { name: "Show thinking" }).click();
  await page.goto("/#/");
  await expect(now).toContainText("Ported the ranking. Now wiring the composer.");
  await expect(parity.locator(".glance .message--thinking")).toHaveCount(0);
});

/** Whether two boxes on screen overlap. */
const overlap = (a: { x: number; y: number; width: number; height: number }, b: { x: number; y: number; width: number; height: number }) =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

test("a window shows its whole exchange: a long reply is never cut, its window grows to hold it, and nothing overlaps", async ({ page }) => {
  const reads = agentsSent(page, "canvas");
  const moves = agentsSent(page, "canvas_move");
  await open(page);
  const checkout = canvasWindow(page, "Checkout copy");
  const photos = canvasWindow(page, "Product photos");
  // The 30-paragraph reply shows to its last line, inside its window, which grew past the others.
  const last = checkout.locator(".glance .message--agent p", { hasText: "Paragraph 30:" });
  await expect(last).toHaveCount(1);
  await expect.poll(async () => (await checkout.boundingBox())!.height).toBeGreaterThan((await photos.boundingBox())!.height * 3);
  const box = (await checkout.boundingBox())!;
  const end = (await last.boundingBox())!;
  expect(end.y + end.height).toBeLessThanOrEqual(box.y + box.height);
  const glance = (await checkout.locator(".glance").boundingBox())!;
  expect(glance.y + glance.height).toBeLessThanOrEqual(box.y + box.height + 1);
  // Its height went with the read, in rows: its title bar and its whole exchange.
  const rows = await checkout.locator(".glance").evaluate((el) => 2 + Math.ceil(el.scrollHeight / 16));
  await expect.poll(() => reads.flatMap((args) => args.sizes ?? []).find((size: { key: string }) => size.key === "k-t4")?.h).toBe(rows);
  expect(reads.at(-1)!.sizes.length).toBeLessThanOrEqual(500);
  // A short exchange stays short, and the frames and the windows in a frame never overlap.
  const frames = await page.locator(".canvas-frame").evaluateAll((all) => all.map((f) => f.getBoundingClientRect().toJSON()));
  for (let i = 0; i < frames.length; i++) for (let j = i + 1; j < frames.length; j++) expect(overlap(frames[i], frames[j])).toBe(false);
  const muxscope = await Promise.all(["Fix the HUD resize", "Release notes", "Web client parity", "Resumed audit"].map(async (title) => (await canvasWindow(page, title).boundingBox())!));
  for (let i = 0; i < muxscope.length; i++) for (let j = i + 1; j < muxscope.length; j++) expect(overlap(muxscope[i], muxscope[j])).toBe(false);
  // A move goes with the same heights.
  await dragBy(page, photos.locator(".canvas-window__bar"), 0, 60);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].sizes).toContainEqual({ key: "k-t4", h: rows });
  // Dropped onto its neighbour, a window moves the least it can to clear it.
  const before = (await checkout.boundingBox())!;
  const target = (await photos.boundingBox())!;
  await dragBy(page, photos.locator(".canvas-window__bar"), before.x - target.x + 20, before.y - target.y + 20);
  await expect.poll(() => moves.length).toBe(2);
  await expect.poll(async () => overlap((await checkout.boundingBox())!, (await photos.boundingBox())!)).toBe(false);
  // Terminal view windows are all the same height, and send none.
  const count = reads.length;
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect.poll(() => reads.length).toBeGreaterThan(count);
  expect(reads.at(-1)!.sizes).toBeUndefined();
  await expect.poll(async () => Math.round((await checkout.boundingBox())!.height - (await photos.boundingBox())!.height)).toBe(0);
});

/** One frame of the page as drawn: when, whether the board shows and its loader, where the board is, and where its windows are and how tall. */
type BoardFrame = { t: number; board: boolean; shows: boolean; loading: boolean; camera: string; windows: string };
/** Logs every frame the page draws from its start, read with `boardFrames`. */
const logBoardFrames = (page: Page) =>
  page.addInitScript(() => {
    const frames: BoardFrame[] = [];
    Object.assign(window, { boardFrames: frames });
    const frame = (t: number) => {
      const board = document.querySelector<HTMLElement>(".canvas__board");
      frames.push({
        t,
        board: !!board,
        shows: !!board && getComputedStyle(board).visibility === "visible",
        loading: !!document.querySelector('.canvas [role="status"][aria-label="Reading the canvas"]'),
        camera: board?.style.transform ?? "",
        windows: [...document.querySelectorAll<HTMLElement>("[data-window]")].map((w) => `${w.dataset.window} ${w.style.left} ${w.style.top} ${w.style.height}`).join(" | "),
      });
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  });
const boardFrames = (page: Page): Promise<BoardFrame[]> => page.evaluate(() => (window as unknown as { boardFrames: BoardFrame[] }).boardFrames);

test("the board shows once it is laid out with its chats' heights, fitted to them, and never resizes as it appears", async ({ page }) => {
  const reads = agentsSent(page, "canvas");
  await logBoardFrames(page);
  await open(page);
  await sized(page);
  await page.waitForTimeout(1200);
  const frames = await boardFrames(page);
  const first = frames.findIndex((f) => f.shows);
  expect(first).toBeGreaterThan(0);
  const shown = frames[first];
  // Until then a quiet loader shows, while the first read comes back without the chats' heights
  // and the board, hidden, is laid out again with them.
  const before = frames.slice(0, first);
  expect(before.some((f) => f.loading)).toBe(true);
  expect(before.some((f) => f.board && f.windows.includes("k-t4") && f.windows !== shown.windows)).toBe(true);
  expect(reads[0].sizes).toBeUndefined();
  expect(reads.at(-1)!.sizes).toContainEqual({ key: "k-t4", h: expect.any(Number) });
  // From its first frame on, nothing moves or resizes, and the loader is gone.
  for (const f of frames.slice(first)) expect(f).toMatchObject({ shows: true, loading: false, camera: shown.camera, windows: shown.windows });
  // Fitted to the board as laid out: every frame in view, the tall window's too.
  const viewport = (await page.locator(".canvas__viewport").boundingBox())!;
  const boxes = await page.locator(".canvas-frame").evaluateAll((all) => all.map((f) => f.getBoundingClientRect().toJSON()));
  for (const box of boxes) {
    expect(box.x).toBeGreaterThanOrEqual(viewport.x - 1);
    expect(box.y).toBeGreaterThanOrEqual(viewport.y - 1);
    expect(box.x + box.width).toBeLessThanOrEqual(viewport.x + viewport.width + 1);
    expect(box.y + box.height).toBeLessThanOrEqual(viewport.y + viewport.height + 1);
  }
  // Nothing hides it again: switching what windows show lays it out anew where it is.
  const count = frames.length;
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect.poll(() => reads.at(-1)?.sizes).toBeUndefined();
  await page.getByRole("radio", { name: "Chat", exact: true }).click();
  await sized(page);
  await page.waitForTimeout(600);
  for (const f of (await boardFrames(page)).slice(count)) expect(f).toMatchObject({ shows: true, loading: false });
});

test("a slow board still shows three seconds after its first read, laid out as it is, and is laid out again in view", async ({ page }) => {
  await logBoardFrames(page);
  // Every read takes four seconds, so the one with the chats' heights comes after the wait.
  await open(page, "#/", {}, { "agents.canvas": 4000 });
  const window = canvasWindow(page, "Checkout copy");
  await expect(page.locator(".canvas__state[role=status]")).toBeVisible();
  await expect(window).toBeVisible({ timeout: 15_000 });
  expect(await page.locator('[data-window="k-t4"]').evaluate((el) => parseFloat((el as HTMLElement).style.height))).toBe(24 * 16);
  await expect(page.locator(".canvas__state")).toHaveCount(0);
  const frames = await boardFrames(page);
  const read = frames.find((f) => f.board)!;
  const shown = frames.find((f) => f.shows)!;
  expect(shown.t - read.t).toBeGreaterThan(2700);
  expect(shown.t - read.t).toBeLessThan(4000);
  // Then that read lays it out with them, and it stays shown.
  await sized(page);
  await expect(window).toBeVisible();
  for (const f of (await boardFrames(page)).slice(frames.indexOf(shown))) expect(f.shows).toBe(true);
});

/** Opens the board at this zoom with a window's middle in the middle of the view, laid out with its chats' heights. */
async function centredOn(page: Page, key: string, zoom: number) {
  await open(page);
  await sized(page);
  const view = await page.locator(`[data-window="${key}"]`).evaluate((el, zoom) => {
    const { left, top, width, height } = (el as HTMLElement).style;
    const viewport = el.closest(".canvas__viewport")!;
    return { x: viewport.clientWidth / 2 - (parseFloat(left) + parseFloat(width) / 2) * zoom, y: viewport.clientHeight / 2 - (parseFloat(top) + parseFloat(height) / 2) * zoom, zoom };
  }, zoom);
  await page.evaluate((view) => localStorage.setItem("muxscope.canvasView", JSON.stringify(view)), view);
  await page.reload();
  await sized(page);
}
/** Logs where a window is on screen every frame the page draws from now, read with `watched`. */
const watch = (page: Page, key: string) =>
  page.evaluate((key) => {
    const seen: { x: number; y: number }[] = [];
    Object.assign(window, { watched: seen });
    const frame = () => {
      const box = document.querySelector(`[data-window="${key}"]`)?.getBoundingClientRect();
      if (box) seen.push({ x: box.x, y: box.y });
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  }, key);
const watched = (page: Page): Promise<{ x: number; y: number }[]> => page.evaluate(() => (window as unknown as { watched: { x: number; y: number }[] }).watched);
/** A window's place or height on the board, in board pixels, as the worker laid it out. */
const laidAt = (page: Page, key: string, side: "left" | "top" | "height") => page.locator(`[data-window="${key}"]`).evaluate((el, side) => parseFloat((el as HTMLElement).style[side]), side);

test("laid out anew, as a reply grows a window or agents come and go, the board keeps the window in view where it is on screen", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  const reads = agentsSent(page, "canvas");
  await centredOn(page, "k-t2", 0.5);
  const hud = canvasWindow(page, "Fix the HUD resize");
  const at = (await hud.boundingBox())!;
  const start = await camera(page);
  const [left, top, tall] = [await laidAt(page, "k-t2", "left"), await laidAt(page, "k-t2", "top"), await laidAt(page, "k-master", "height")];
  await watch(page, "k-t2");
  // Master's long reply makes its window taller, and its frame pushes every frame under it down, this one too.
  const long = Array.from({ length: 12 }, (_, i) => `Paragraph ${i + 1} of a long answer.`).join("\n\n");
  await fetch(`${MOCK}/say?topic=master&text=${encodeURIComponent(long)}`);
  await expect.poll(() => laidAt(page, "k-master", "height")).toBeGreaterThan(tall + 100);
  await expect.poll(() => laidAt(page, "k-t2", "top")).toBeGreaterThan(top + 100);
  expect((await camera(page)).y).toBeLessThan(start.y - 50);
  // An agent that starts in a frame to its left pushes its frame right, and one that exits there brings it back.
  await fetch(`${MOCK}/topics?group=g-shop&n=1`);
  await expect.poll(() => laidAt(page, "k-t2", "left")).toBeGreaterThan(left + 300);
  await expect(canvasWindow(page, "Extra agent 1").locator(".glance")).toContainText("No messages yet.");
  await fetch(`${MOCK}/exit?topic=t5`);
  await expect(canvasWindow(page, "Product photos")).toHaveCount(0);
  await expect.poll(() => laidAt(page, "k-t2", "left")).toBe(left);
  await page.waitForTimeout(400);
  // Not once, not for a frame, did the window move on screen.
  const seen = await watched(page);
  expect(seen.length).toBeGreaterThan(30);
  for (const p of seen) expect(Math.max(Math.abs(p.x - at.x), Math.abs(p.y - at.y))).toBeLessThanOrEqual(1);

  // A pan the owner is making carries on from there, never snapping back.
  const grab = middle((await hud.locator(".canvas-window__body").boundingBox())!);
  const before = await camera(page);
  await page.mouse.move(grab.x, grab.y);
  await page.mouse.down();
  await page.mouse.move(grab.x + 60, grab.y + 40, { steps: 4 });
  await movedBy(page, before, 60, 40);
  const raised = await laidAt(page, "k-t2", "top");
  await fetch(`${MOCK}/say?topic=master&text=${encodeURIComponent("Done.")}`);
  await expect.poll(() => laidAt(page, "k-t2", "top")).toBeLessThan(raised - 100);
  const shifted = await camera(page);
  expect(shifted.y).toBeGreaterThan(before.y + 40 + 50);
  await page.mouse.move(grab.x + 120, grab.y + 80, { steps: 4 });
  await movedBy(page, shifted, 60, 40);
  await page.mouse.up();
  const panned = (await hud.boundingBox())!;
  expect(Math.abs(panned.x - at.x - 120)).toBeLessThanOrEqual(1);
  expect(Math.abs(panned.y - at.y - 80)).toBeLessThanOrEqual(1);
  // So does a drag on the minimap, from the part in view.
  const map = middle((await page.locator(".canvas-map__view").boundingBox())!);
  await page.mouse.move(map.x, map.y);
  await page.mouse.down();
  await page.mouse.move(map.x + 6, map.y, { steps: 3 });
  await expect.poll(async () => (await hud.boundingBox())!.x).toBeLessThan(panned.x - 40);
  const held = (await hud.boundingBox())!;
  const lowered = await laidAt(page, "k-t2", "top");
  await fetch(`${MOCK}/say?topic=master&text=${encodeURIComponent(long)}`);
  await expect.poll(() => laidAt(page, "k-t2", "top")).toBeGreaterThan(lowered + 100);
  expect(Math.abs((await hud.boundingBox())!.y - held.y)).toBeLessThanOrEqual(1);
  await page.mouse.move(map.x + 8, map.y);
  await expect.poll(async () => (await hud.boundingBox())!.x).toBeLessThan(held.x - 10);
  await page.mouse.up();
  expect(Math.abs((await hud.boundingBox())!.y - held.y)).toBeLessThanOrEqual(1);
  const dragged = (await hud.boundingBox())!;

  // The owner's own moves move only what they move: the window goes where it is dropped, and the view stays.
  const view = await camera(page);
  const count = reads.length;
  await dragBy(page, hud.locator(".canvas-window__bar"), 0, 120);
  await expect.poll(() => moves.length).toBe(1);
  await expect.poll(() => reads.length).toBeGreaterThan(count);
  await expect.poll(async () => (await hud.boundingBox())!.y).toBeGreaterThan(dragged.y + 100);
  await page.waitForTimeout(400);
  expect(await camera(page)).toEqual(view);
});

test("the toolbar switches every window between its chat and its terminal, and this browser keeps the choice", async ({ page }) => {
  const reads = agentsSent(page, "screens");
  await open(page);
  const parity = canvasWindow(page, "Web client parity");
  await expect(parity.locator(".glance")).toBeVisible();
  // Beside the side panel, the toolbar, the plan's limits, and the minimap never cover one another.
  await expect(page.getByRole("button", { name: /^Usage of / })).toContainText("wk");
  const boxes = await Promise.all([".canvas__toolbar", ".canvas-usage", ".canvas__minimap"].map(async (selector) => (await page.locator(selector).boundingBox())!));
  const apart = (a: (typeof boxes)[0], b: (typeof boxes)[0]) => a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
  expect([apart(boxes[0], boxes[1]), apart(boxes[0], boxes[2]), apart(boxes[1], boxes[2])]).toEqual([true, true, true]);
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect(page.getByRole("radio", { name: "Terminal", exact: true })).toHaveAttribute("aria-checked", "true");
  await expect(parity.getByLabel("Terminal screen")).toBeVisible();
  await expect(page.locator(".glance")).toHaveCount(0);
  await expect.poll(() => reads.length).toBeGreaterThan(0);
  await page.reload();
  await expect(parity.getByLabel("Terminal screen")).toBeVisible();
  await expect(page.getByRole("radio", { name: "Terminal", exact: true })).toHaveAttribute("aria-checked", "true");
  await page.getByRole("radio", { name: "Chat", exact: true }).click();
  await expect(parity.locator(".glance")).toBeVisible();
  const count = reads.length;
  await page.reload();
  await expect(parity.locator(".glance")).toBeVisible();
  await page.waitForTimeout(2000);
  expect(reads).toHaveLength(count);
  expect(await page.evaluate(() => localStorage.getItem("muxscope.canvasMode"))).toBe(JSON.stringify("chat"));
});

test("a press held on a window's chat opens its menu there: its chat, back to the board as it was, and a voice note", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  // On the reply's text in its chat, not its title bar.
  const at = middle((await window.locator(".glance .message--agent p").first().boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await page.mouse.up();
  await expect(window).toHaveClass(/is-selected/);
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  // Open chat opens it; back, the camera, the view, and the selection are as they were.
  const camera = await page.locator(".canvas__board").getAttribute("style");
  await page.getByRole("menuitem", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/#\/$/);
  await expect(window).toHaveClass(/is-selected/);
  expect(await page.locator(".canvas__board").getAttribute("style")).toBe(camera);
  await expect(window.locator(".glance")).toBeVisible();
  // Voice note records one for it without leaving the board.
  const reply = middle((await window.locator(".glance .message--agent p").nth(2).boundingBox())!);
  await page.mouse.click(reply.x, reply.y, { button: "right" });
  await expectMenuAt(page, reply);
  await page.getByRole("menuitem", { name: "Voice note" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("status", { name: "Recording" })).toBeVisible();
  await expect(dialog).toContainText("Checkout copy");
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/$/);
});

test("a click selects a window and shows nothing over it; the menu is a right-click or a held press away", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  // On the reply's text, well down the tall window.
  const at = middle((await window.locator(".glance .message--agent p", { hasText: "Paragraph 6:" }).boundingBox())!);
  await page.mouse.click(at.x, at.y);
  await expect(window).toHaveClass(/is-selected/);
  await page.waitForTimeout(600);
  await expect(window.getByRole("button", { name: /^(Open chat|Voice note|Resume)$/ })).toHaveCount(0);
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/$/);
  // Its title bar too.
  await page.keyboard.press("Escape");
  await expect(window).not.toHaveClass(/is-selected/);
  await window.locator(".canvas-window__title").click();
  await expect(window).toHaveClass(/is-selected/);
  await expect(window.getByRole("button", { name: /^(Open chat|Voice note)$/ })).toHaveCount(0);
});

test("right-clicking a window's terminal opens its menu at the pointer, its chat and a voice note first", async ({ page }) => {
  await open(page, "#/", { ...nearTop, ...terminalView });
  const window = canvasWindow(page, "Checkout copy");
  const screen = window.getByLabel("Terminal screen");
  await expect(screen).toBeVisible();
  const box = (await screen.boundingBox())!;
  const at = { x: box.x + box.width / 2, y: box.y + Math.min(box.height / 2, 60) };
  await page.mouse.click(at.x, at.y, { button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await expect(window).toHaveClass(/is-selected/);
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  await page.keyboard.press("Escape");
  // Held there, the same menu.
  await page.mouse.move(at.x + 20, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.mouse.up();
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  await page.getByRole("menuitem", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("a double click opens the chat, and nothing else", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  const body = (await window.locator(".canvas-window__body").boundingBox())!;
  await page.mouse.dblclick(body.x + body.width * 0.75, body.y + body.height / 2);
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  // Two separate clicks only select it.
  await page.goBack();
  await page.keyboard.press("Escape");
  await expect(window).not.toHaveClass(/is-selected/);
  await page.mouse.click(body.x + body.width * 0.25, body.y + body.height / 2);
  await page.mouse.click(body.x + body.width * 0.25, body.y + body.height / 2, { delay: 0 });
  await page.waitForTimeout(300);
  await expect(page).toHaveURL(/#\/$/);
  await expect(window).toHaveClass(/is-selected/);
});

test("a frame's header offers the 12 project colors, its own checked, and picking one recolors the project", async ({ page }) => {
  const picks = agentsSent(page, "canvas_color");
  await open(page);
  const label = page.getByRole("group", { name: "hub: Ready" });
  const frame = page.locator('.canvas-frame[data-project="hub"]');
  const colorOf = (target: ReturnType<Page["locator"]>) => target.evaluate((el) => getComputedStyle(el).getPropertyValue("--project").trim());
  const amber = await colorOf(frame);
  await label.click({ button: "right" });
  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitemradio")).toHaveCount(12);
  await expect(menu.getByRole("menuitemradio", { name: "Amber" })).toHaveAttribute("aria-checked", "true");
  await expect(menu.getByRole("menuitemradio", { name: "Sky" })).toHaveAttribute("aria-checked", "false");
  // Each swatch is that color as this theme draws it.
  expect(await menu.getByRole("menuitemradio", { name: "Amber" }).locator(".swatch-dot").evaluate((el) => getComputedStyle(el).getPropertyValue("--swatch").trim())).toBe(amber);
  await menu.getByRole("menuitemradio", { name: "Sky" }).click();
  await expect(menu).toHaveCount(0);
  await expect.poll(() => picks.length).toBe(1);
  expect(picks[0]).toEqual({ project: "hub", color: 5 });
  await expect.poll(() => colorOf(frame)).not.toBe(amber);
  const sky = await colorOf(frame);
  // Its header and the lines from it change with it.
  expect(await colorOf(label)).toBe(sky);
  expect(await colorOf(page.locator('[data-tree="hub>dot"]'))).toBe(sky);
  // A held press on the header opens them too, the new one checked, and the color holds after a reload.
  const at = middle((await label.boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(menu.getByRole("menuitemradio", { name: "Sky" })).toHaveAttribute("aria-checked", "true");
  await page.mouse.up();
  await page.keyboard.press("Escape");
  expect(picks).toHaveLength(1);
  await page.reload();
  await expect.poll(() => colorOf(frame)).toBe(sky);
});

test("an ended agent that started a live one shows dimmed with its last exchange, and offers its chat and to resume it", async ({ page }) => {
  await open(page);
  await sized(page);
  const ended = canvasWindow(page, "Health check");
  await expect(ended).toHaveClass(/is-ended/);
  await expect(ended.locator(".canvas-window__ended")).toHaveText("Ended");
  await expect(ended.locator(".canvas-window__body")).toHaveCSS("opacity", "0.55");
  // Its last exchange, never a terminal; and a line to the live agent it started.
  await expect(ended.locator(".glance .message--owner")).toContainText("Check the cluster and report anything unusual.");
  await expect(ended.locator(".glance .message--agent")).toContainText("All nodes are healthy.");
  await expect(page.locator('[data-edge="k-t8>k-t3"]')).toHaveCount(1);
  // Its menu, from its title bar or held on its chat: its chat, and Resume, which asks first.
  await ended.locator(".canvas-window__title").click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Open chat", "Resume"]);
  await expect(ended).toHaveClass(/is-selected/);
  await expect(ended.getByRole("button", { name: /^(Open chat|Resume)$/ })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Resume" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Resume Health check?" })).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  const at = middle((await ended.locator(".glance .message--agent").boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.mouse.up();
  await expect(page.getByRole("menuitem")).toHaveText(["Open chat", "Resume"]);
  await page.getByRole("menuitem", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t8$/);
  await page.goBack();
  // In Terminal view it still has no screen.
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect(ended).toContainText("This conversation has ended.");
  await expect(ended.getByLabel("Terminal screen")).toHaveCount(0);
});

test("a toolbar toggle shows every recent ended agent too, kept for this browser and sent with reads, moves, and tidies", async ({ page }) => {
  const reads = agentsSent(page, "canvas");
  const moves = agentsSent(page, "canvas_move");
  const tidies = agentsSent(page, "canvas_tidy");
  await open(page, "#/", terminalView);
  const toggle = page.getByRole("button", { name: "Show ended agents" });
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  const coach = canvasWindow(page, "Personal coach");
  await expect(coach).toHaveCount(0);
  await expect(canvasWindow(page, "Health check")).toBeVisible();
  expect(reads.every((args) => args.exited === undefined)).toBe(true);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => reads.at(-1)?.exited).toBe(true);
  await expect(coach).toHaveClass(/is-ended/);
  await expect(canvasWindow(page, "Old pricing experiment")).toHaveClass(/is-ended/);
  // Without a chat it shows what it last said, and offers only to resume it.
  await expect(coach).toContainText("Plan this week's sessions.");
  await coach.locator(".canvas-window__title").click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Resume"]);
  await page.keyboard.press("Escape");
  // Moves and tidies say so too. (The ended agents grew the board around the window in the middle of the view,
  // which stayed where it was, so it is fitted again first.)
  await page.getByRole("button", { name: "Fit all" }).click();
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 0, 120);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].exited).toBe(true);
  await page.getByRole("button", { name: "Tidy" }).click();
  await page.getByRole("dialog", { name: "Tidy the board?" }).getByRole("button", { name: "Tidy" }).click();
  await expect.poll(() => tidies.length).toBe(1);
  expect(tidies[0]).toEqual({ exited: true });
  // The choice holds after a reload, and turned off, only the ended agents that started live ones stay.
  await page.reload();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(coach).toBeVisible();
  await toggle.click();
  await expect(coach).toHaveCount(0);
  await expect(canvasWindow(page, "Health check")).toBeVisible();
  expect(await page.evaluate(() => localStorage.getItem("muxscope.canvasExited"))).toBe("false");
});

test("a schedule that started agents shows as a note above them, joined to them, that drags and opens the schedule", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page);
  await sized(page);
  const note = page.locator('[data-note="note:daily-health-check:muxscope"]');
  await expect(note.locator(".canvas-note__title")).toHaveText("daily-health-check");
  await expect(note.locator(".canvas-note__detail")).toHaveText("Check the cluster and report anything unusual.");
  // In its frame's color, above the ended agent it started, with a line to it.
  const colorOf = (target: ReturnType<Page["locator"]>) => target.evaluate((el) => getComputedStyle(el).getPropertyValue("--project").trim());
  expect(await colorOf(note)).toBe(await colorOf(page.locator('.canvas-frame[data-project="muxscope"]')));
  const ended = canvasWindow(page, "Health check");
  expect((await note.boundingBox())!.y).toBeLessThan((await ended.boundingBox())!.y);
  await expect(page.locator('[data-edge="note:daily-health-check:muxscope>k-t8"]')).toHaveCount(1);
  // A right-click or a held press offers its schedule.
  await note.click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Open schedule"]);
  await page.keyboard.press("Escape");
  const at = middle((await note.boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menuitem", { name: "Open schedule" })).toBeVisible();
  await page.mouse.up();
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/$/);
  // It drags like a window.
  await dragBy(page, note, 0, -30);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].moves.map((m: { key: string }) => m.key)).toEqual(["note:daily-health-check:muxscope"]);
  // A click opens the schedule; back from it, the board is as it was.
  await page.waitForTimeout(600);
  const camera = await page.locator(".canvas__board").getAttribute("style");
  await note.click();
  await expect(page).toHaveURL(/#\/schedule\/daily-health-check$/);
  await expect(page.getByRole("main").getByText("Check the cluster and report anything unusual.").first()).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/#\/$/);
  await expect(note).toBeVisible();
  expect(await page.locator(".canvas__board").getAttribute("style")).toBe(camera);
});

test("shows the plan's limits for Master, then for the selected agent, and opens its usage", async ({ page }) => {
  await open(page);
  const usage = page.getByRole("button", { name: /^Usage of / });
  await expect(usage).toHaveAccessibleName("Usage of Master");
  await expect(usage).toContainText("Claude");
  await expect(usage).toContainText("5%5h");
  await expect(usage).toContainText("61%wk");
  await canvasWindow(page, "Fix the HUD resize").locator(".canvas-window__body").click();
  await expect(usage).toHaveAccessibleName("Usage of Fix the HUD resize");
  await expect(usage).toContainText("37%5h");
  await expect(usage).toContainText("88%wk");
  await usage.click();
  await expect(page.getByRole("dialog").getByRole("heading", { name: "Fix the HUD resize" })).toBeVisible();
});

test("hides the overview panel and remembers it", async ({ page }) => {
  await open(page);
  const panel = page.getByRole("complementary", { name: "Overview panel" });
  await expect(panel).toBeVisible();
  await panel.getByRole("button", { name: "Hide the side panel" }).click();
  await expect(panel).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("button", { name: "Show the side panel" })).toBeVisible();
  await expect(panel).toHaveCount(0);
  await page.getByRole("button", { name: "Show the side panel" }).click();
  await expect(panel.getByRole("region", { name: "Needs you" })).toBeVisible();
});

test("starts with the overview panel hidden where the board needs the room", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page, "#/", terminalView);
  await expect(page.getByRole("complementary", { name: "Overview panel" })).toHaveCount(0);
  await expect(canvasWindow(page, "Master").getByLabel("Terminal screen")).toBeVisible();
});

// MARK: Managers and their teams

/** The chat list's selection bar. */
const selectionBar = (page: Page) => page.getByRole("toolbar", { name: "Selected agents" });
const projectGroup = (page: Page, name: string) => page.locator(".sidebar").getByRole("region", { name, exact: true });
/** A chat's row by its exact title, not by a preview that mentions it. */
const titled = (scope: ReturnType<typeof projectGroup>, title: string) => scope.locator(".row").filter({ has: scope.page().locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });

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
  const listed = await projectGroup(page, "muxscope")
    .locator(".row")
    .evaluateAll((rows) => rows.map((r) => ({ title: r.querySelector(".row__title")?.textContent, member: r.classList.contains("row--member"), x: r.getBoundingClientRect().x })));
  const at = listed.findIndex((r) => r.title === "Fix the HUD resize");
  expect(listed.slice(at + 1, at + 3).map((r) => r.title).sort()).toEqual(["Resumed audit", "Web client parity"]);
  expect(listed.slice(at + 1, at + 3).every((r) => r.member && r.x > listed[at].x)).toBe(true);
  // The project's own page nests them the same way.
  await page.locator(".project__toggle", { hasText: "muxscope" }).click();
  const agents = page.getByRole("main", { name: "muxscope" }).getByRole("region", { name: "Agents" });
  await expect(agents.locator(".row--member")).toHaveCount(2);
  await expect(agents.locator(".row", { hasText: "Fix the HUD resize" }).locator(".team-tag--manager")).toBeVisible();
});

test("tags managers wherever their names show, and members wherever they are not beneath their manager", async ({ page }) => {
  await open(page);
  const lead = row(page, "Docs lead");
  await expect(lead.locator(".team-tag--manager")).toHaveText("Manager");
  // Beneath its manager, from another project, a member wears no tag.
  const sweep = titled(projectGroup(page, "docs-site"), "Changelog sweep");
  await expect(sweep).toHaveClass(/row--member/);
  await expect(sweep.locator(".team-tag")).toHaveCount(0);
  await expect(page.locator(".sidebar .row--member .team-tag--member")).toHaveCount(0);
  await expect(titled(projectGroup(page, "acme-art.shop"), "Changelog sweep")).toHaveCount(0);
  // A search that leaves its manager out lists it alone, tagged with its manager's name.
  await page.getByLabel("Search chats").fill("sweep");
  const alone = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Changelog sweep$/ }) });
  await expect(alone).not.toHaveClass(/row--member/);
  const tag = alone.locator(".team-tag--member");
  await expect(tag).toHaveText("Docs leadManaged by Docs lead");
  await expect(tag.locator(".visually-hidden")).toHaveText("Managed by Docs lead");
  await expect(tag).toBeVisible();
  await page.getByLabel("Search chats").fill("");
  // History lists every agent away from its manager.
  await page.getByRole("radio", { name: "History" }).click();
  const history = (title: string) => page.locator(".sidebar .row--history").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });
  await expect(history("Fix the HUD resize").locator(".team-tag--manager")).toHaveText("Manager");
  // A member's manager goes on the metadata line, so its own name keeps the first.
  await expect(history("Web client parity").locator(".row__subtitle .team-tag--member")).toContainText("Fix the HUD resize");
  await expect(history("Web client parity").locator(".row__top .team-tag")).toHaveCount(0);
  await expect(history("Web client parity").locator(".row__subtitle")).toHaveText("muxscopeFix the HUD resizeManaged by Fix the HUD resize");
  // Its provider is an icon, named for assistive technology.
  await expect(history("Web client parity").locator(".row__subtitle").getByRole("img", { name: "Claude" })).toBeVisible();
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
  await expect(header.getByRole("link", { name: "Managed by Fix the HUD resize" })).toBeVisible();
  await expect(header.locator(".team-tag--manager")).toHaveCount(0);
  await header.getByRole("link", { name: "Managed by Fix the HUD resize" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
  await expect(page.getByRole("main", { name: "Fix the HUD resize" }).locator(".chat__head .team-tag--manager")).toHaveText("Manager");
  // The overview and the board tag them too, never the Master.
  await page.getByRole("button", { name: "Overview" }).click();
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.getByRole("region", { name: "Needs you" }).locator("li", { hasText: "Fix the HUD resize" }).locator(".team-tag--manager")).toHaveText("Manager");
  await expect(canvasWindow(page, "Fix the HUD resize").locator(".canvas-window__bar .team-tag--manager")).toHaveText("Manager");
  await expect(canvasWindow(page, "Web client parity").locator(".canvas-window__bar .team-tag--member")).toContainText("Fix the HUD resize");
  await expect(canvasWindow(page, "Master").locator(".team-tag")).toHaveCount(0);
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
  // A member listed alone leads its second line with its manager's name.
  await page.getByLabel("Search chats").fill("parity");
  const alone = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Web client parity$/ }) });
  await expect(alone.locator(".row__bottom .team-tag--member")).toContainText("Review team agents");
  await expect(alone.locator(".row__top .team-tag")).toHaveCount(0);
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
  await expect(projectGroup(page, "muxscope").locator(".row__fold")).toHaveCount(1);
  await fold.click();
  const unfold = manager.getByRole("button", { name: "Show Fix the HUD resize’s team" });
  await expect(unfold).toHaveAttribute("aria-expanded", "false");
  await expect(projectGroup(page, "muxscope").locator(".row--member")).toHaveCount(0);
  await expect(row(page, "Web client parity")).toHaveCount(0);
  await expect(manager.locator(".row__folded")).toHaveText("2 hidden");
  await expect(manager.locator(".row__folded .state-dot")).toHaveCount(0);
  // A hidden member asking shows on its manager.
  await fetch(`${MOCK}/ask?topic=t1&question=release`);
  await expect(manager.locator(".row__folded").getByRole("img", { name: "Question waiting" })).toBeVisible();
  await expect(manager.locator(".row__folded")).toHaveAttribute("title", "2 members hidden, 1 needs you");
  // This device remembers it.
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(manager.locator(".row__folded")).toHaveText("2 hidden");
  await expect(row(page, "Web client parity")).toHaveCount(0);
  expect(await page.evaluate(() => localStorage.getItem("muxscope.foldedTeams"))).toBe(JSON.stringify(["t2"]));
  // A search shows matching members anyway: alone, or beneath their manager.
  const search = page.getByLabel("Search chats");
  await search.fill("parity");
  await expect(row(page, "Web client parity")).toBeVisible();
  await search.fill("muxscope");
  await expect(row(page, "Web client parity")).toHaveClass(/row--member/);
  await expect(manager.getByRole("button", { name: "Hide Fix the HUD resize’s team" })).toBeDisabled();
  await search.fill("");
  await expect(row(page, "Web client parity")).toHaveCount(0);
  // Alt+Down steps over the hidden members.
  await row(page, "Fix the HUD resize").click();
  await expect(page.getByRole("main", { name: "Fix the HUD resize" })).toBeVisible();
  await page.keyboard.press("Alt+ArrowDown");
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  // From the keyboard.
  await unfold.focus();
  await page.keyboard.press("Enter");
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  await expect(projectGroup(page, "muxscope").locator(".row--member")).toHaveCount(2);
  await expect(manager.locator(".row__folded")).toHaveCount(0);
  await page.reload();
  await expect(projectGroup(page, "muxscope").locator(".row--member")).toHaveCount(2);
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
  // A member stands alone in a search, tagged with its direct manager.
  await page.getByLabel("Search chats").fill("error codes");
  const alone = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^Error codes table$/ }) });
  await expect(alone).not.toHaveClass(/row--member/);
  await expect(alone.locator(".team-tag--member")).toContainText("API reference lead");
  // The sub-manager alone wears both tags.
  await page.getByLabel("Search chats").fill("API reference");
  const subAlone = page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: /^API reference lead$/ }) });
  await expect(subAlone.locator(".team-tag--manager")).toHaveText("Manager");
  await expect(subAlone.locator(".team-tag--member")).toContainText("Docs lead");
  await page.getByLabel("Search chats").fill("");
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
  await page.getByRole("menuitem", { name: "Remove from Manager" }).click();
  await expect(page.locator(".toast")).toHaveText("Removed 1 agent from its manager");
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
  await expect(page.locator(".toast")).toContainText("Started a manager in acme-art.shop");
  await expect(bar).toHaveCount(0);
  const shop = projectGroup(page, "acme-art.shop");
  const manager = shop.locator(".row:not(.row--launch)", { hasText: "New manager" });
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
  // It shows beneath its manager, and no longer in its own project.
  await expect(titled(projectGroup(page, "muxscope"), "Checkout copy")).toHaveClass(/row--member/);
  await expect(titled(projectGroup(page, "acme-art.shop"), "Checkout copy")).toHaveCount(0);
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
  await page.getByRole("menuitem", { name: "Remove from Manager" }).click();
  await expect(page.locator(".toast")).toHaveText("Removed 1 agent from its manager");
  await expect(row(page, "Resumed audit")).not.toHaveClass(/row--member/);
  await expect(row(page, "Fix the HUD resize").locator(`.team-tag--manager[title="Manager of 1 agent"]`)).toBeVisible();
  // A selection with a manager: it may join a team, and its team ends only once confirmed.
  await page.getByRole("button", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Fix the HUD resize" }).click();
  const bar = selectionBar(page);
  await expect(bar.getByRole("button", { name: "New Manager" })).toBeEnabled();
  await expect(bar.getByRole("button", { name: "Add to Manager…" })).toBeEnabled();
  await bar.getByRole("button", { name: "Remove from Manager" }).click();
  const confirm = page.getByRole("dialog", { name: "Dissolve Fix the HUD resize’s team?" });
  await expect(confirm.locator(".confirm__items li")).toHaveText(["Fix the HUD resize: 1 agent"]);
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(row(page, "Web client parity")).toHaveClass(/row--member/);
  await bar.getByRole("button", { name: "Remove from Manager" }).click();
  await page.getByRole("dialog", { name: "Dissolve Fix the HUD resize’s team?" }).getByRole("button", { name: "Remove from Manager" }).click();
  await expect(page.locator(".toast")).toHaveText("Dissolved 1 team");
  await expect(projectGroup(page, "muxscope").locator(".row--member")).toHaveCount(0);
  await expect(row(page, "Fix the HUD resize").locator(".team-tag--manager")).toHaveCount(0);
  await expect(bar).toHaveCount(0);
});

test("stops a manager managing from its menu, once confirmed", async ({ page }) => {
  await open(page);
  await row(page, "Fix the HUD resize").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Stop Managing" }).click();
  const confirm = page.getByRole("dialog", { name: "Dissolve Fix the HUD resize’s team?" });
  await expect(confirm).toContainText("2 agents leave the team");
  await confirm.getByRole("button", { name: "Stop Managing" }).click();
  await expect(page.locator(".toast")).toHaveText("Dissolved 1 team");
  await expect(projectGroup(page, "muxscope").locator(".row--member")).toHaveCount(0);
  // The Master's menu never offers it.
  await row(page, "Master").first().click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Stop Managing" })).toHaveCount(0);
  await expect(page.getByRole("menuitem", { name: "Remove from Manager" })).toHaveCount(0);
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
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  const type = dialog.getByRole("radiogroup", { name: "Type" });
  await expect(type.getByRole("radio", { name: "Agent" })).toHaveAttribute("aria-checked", "true");
  await expect(dialog.getByLabel("Request")).toHaveCount(0);
  await type.getByRole("radio", { name: "Manager" }).click();
  await expect(dialog.getByRole("heading")).toHaveText("New manager");
  await expect(dialog).toContainText("No agents yet");
  await expect(dialog.getByRole("button", { name: "Start manager" })).toBeDisabled();
  // Picking its project starts nothing: the request comes first.
  await dialog.getByRole("option", { name: /^dot/ }).click();
  await expect(page.locator(".toast")).toHaveCount(0);
  await dialog.getByLabel("Request").fill("Set up the dotfiles repo.");
  // Started, but without its brief: a warning, not an error.
  await fetch(`${MOCK}/fail?request=brief&message=${encodeURIComponent("It did not take input in time")}`);
  await dialog.getByRole("button", { name: "Start manager" }).click();
  await expect(page.locator(".toast--warning")).toContainText("without its brief: It did not take input in time");
  await expect(dialog).toHaveCount(0);
  const manager = projectGroup(page, "dot").locator(".row:not(.row--launch)", { hasText: "New manager" });
  await expect(manager.locator(`.team-tag--manager[title="Manager of 0 agents"]`)).toBeVisible();
});

/** The `create` arguments the mock took, in order. */
async function launched(): Promise<Record<string, unknown>[]> {
  return (await fetch(`${MOCK}/launches`)).json();
}

/** A segmented choice's options and the one that is on. */
async function segments(dialog: ReturnType<Page["getByRole"]>, name: string) {
  const group = dialog.getByRole("radiogroup", { name, exact: true });
  return { options: await group.getByRole("radio").allTextContents(), on: await group.getByRole("radio", { checked: true }).textContent() };
}

test("starts an agent on a model and effort of its provider's, sending only what was chosen", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  // The server's default provider, Claude, suggests its models.
  await expect(dialog.getByRole("radiogroup", { name: "Model" })).toBeVisible();
  expect(await segments(dialog, "Model")).toEqual({ options: ["Default", "opus", "sonnet", "haiku", "Other…"], on: "Default" });
  expect(await segments(dialog, "Effort")).toEqual({ options: ["Default", "low", "medium", "high", "xhigh", "max"], on: "Default" });
  // A provider keeps only what it has: an effort it takes, never another's model.
  await dialog.getByRole("radiogroup", { name: "Effort" }).getByRole("radio", { name: "high", exact: true }).click();
  await dialog.getByRole("radio", { name: "opus" }).click();
  await dialog.getByRole("radio", { name: "Codex" }).click();
  expect(await segments(dialog, "Model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect(await segments(dialog, "Effort")).toEqual({ options: ["Default", "minimal", "low", "medium", "high", "xhigh"], on: "high" });
  await dialog.getByRole("radio", { name: "OMP" }).click();
  expect((await segments(dialog, "Effort")).on).toBe("high");
  await dialog.getByRole("radiogroup", { name: "Effort" }).getByRole("radio", { name: "max" }).click();
  await dialog.getByRole("radio", { name: "Codex" }).click();
  expect((await segments(dialog, "Effort")).on).toBe("Default");
  // OpenCode takes no effort.
  await dialog.getByRole("radio", { name: "OpenCode" }).click();
  await expect(dialog.getByRole("radiogroup", { name: "Effort" })).toHaveCount(0);
  // Any other model can be typed, as one word.
  await dialog.getByRole("radio", { name: "Claude" }).click();
  await dialog.getByRole("radio", { name: "Other…" }).click();
  const model = dialog.getByLabel("Model name");
  await expect(model).toBeFocused();
  await model.fill("two words");
  await expect(dialog.getByText("A model name is one word.")).toBeVisible();
  await dialog.getByRole("radiogroup", { name: "Effort" }).getByRole("radio", { name: "xhigh" }).click();
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  await expect(dialog).toBeVisible();
  expect(await launched()).toEqual([]);
  await model.fill("claude-opus-4-1");
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  await expect(page.locator(".toast")).toContainText("Starting an agent in dot");
  expect(await launched()).toEqual([{ project: "dot", cwd: "/home/me/projects/dot", provider: "claude", model: "claude-opus-4-1", effort: "xhigh" }]);
  // Left on its defaults, it sends neither.
  await page.getByRole("button", { name: "New agent" }).click();
  await expect(dialog.getByRole("radiogroup", { name: "Model" })).toBeVisible();
  expect((await segments(dialog, "Model")).on).toBe("Default");
  await dialog.getByRole("radiogroup", { name: "Provider" }).getByRole("radio", { name: "Default" }).click();
  await dialog.locator(".project-option", { hasText: "dot" }).click();
  await expect.poll(async () => (await launched()).length).toBe(2);
  expect((await launched())[1]).toEqual({ project: "dot", cwd: "/home/me/projects/dot" });
});

test("starts a manager on a model and effort, and its team's, sending only the team parts set", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("radiogroup", { name: "Team model" })).toHaveCount(0);
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" }).click();
  // Default is the config's team choice, named where it has one.
  await expect(dialog.getByRole("radiogroup", { name: "Team model" })).toBeVisible();
  expect(await segments(dialog, "Team model")).toEqual({ options: ["Default (sonnet)", "opus", "sonnet", "haiku", "Other…"], on: "Default (sonnet)" });
  expect(await segments(dialog, "Team effort")).toEqual({ options: ["Default (high)", "low", "medium", "high", "xhigh", "max"], on: "Default (high)" });
  await dialog.getByRole("radio", { name: "Codex" }).click();
  expect(await segments(dialog, "Team model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect((await segments(dialog, "Team effort")).options[0]).toBe("Default");
  await dialog.getByRole("radio", { name: "Claude" }).click();
  await dialog.getByRole("radiogroup", { name: "Model", exact: true }).getByRole("radio", { name: "haiku" }).click();
  await dialog.getByRole("radiogroup", { name: "Effort", exact: true }).getByRole("radio", { name: "low" }).click();
  // Its team runs on a typed model, checked as its own is, and the config's effort.
  await dialog.getByRole("radiogroup", { name: "Team model" }).getByRole("radio", { name: "Other…" }).click();
  const teamModel = dialog.getByLabel("Team model name");
  await expect(teamModel).toBeFocused();
  await teamModel.fill("two words");
  await expect(dialog.getByText("A model name is one word.")).toBeVisible();
  await dialog.getByRole("option", { name: /^dot/ }).click();
  await expect(dialog.getByRole("button", { name: "Start manager" })).toBeDisabled();
  await teamModel.fill("claude-opus-4-1");
  await dialog.getByRole("button", { name: "Start manager" }).click();
  await expect(page.locator(".toast")).toContainText("Started a manager in dot");
  expect(await launched()).toEqual([{ project: "dot", cwd: "/home/me/projects/dot", provider: "claude", model: "haiku", effort: "low", manager: true, team: { claude: { model: "claude-opus-4-1" } } }]);
  // Its chat shows what its team runs on.
  await row(page, "New claude manager").click();
  await page.getByRole("main", { name: "New claude manager" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Team model & effort…" }).click();
  const team = page.getByRole("dialog", { name: "Team model & effort" });
  await expect(team.getByLabel("Claude model name")).toHaveValue("claude-opus-4-1");
  expect((await segments(team, "Claude effort")).on).toBe("Default (high)");
  await team.getByRole("button", { name: "Close" }).click();
  // Left on the config's, it sends no team.
  await page.getByRole("button", { name: "New agent" }).click();
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" }).click();
  await dialog.getByRole("radio", { name: "Codex" }).click();
  await dialog.getByRole("radiogroup", { name: "Team effort" }).getByRole("radio", { name: "high", exact: true }).click();
  await dialog.getByRole("radiogroup", { name: "Team effort" }).getByRole("radio", { name: "Default" }).click();
  await dialog.getByRole("option", { name: /^dot/ }).click();
  await dialog.getByRole("button", { name: "Start manager" }).click();
  await expect.poll(async () => (await launched()).length).toBe(2);
  expect((await launched())[1]).toEqual({ project: "dot", cwd: "/home/me/projects/dot", provider: "codex", manager: true });
});

/** The `set_team_choice` arguments the mock took, in order. */
async function teamChoiceSets(): Promise<Record<string, unknown>[]> {
  return (await fetch(`${MOCK}/team-choices`)).json();
}

test("changes what a manager's agents run on, provider by provider, keeping what was refused", async ({ page }) => {
  await open(page);
  await row(page, "Fix the HUD resize").click();
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Team model & effort…" }).click();
  const dialog = page.getByRole("dialog", { name: "Team model & effort" });
  await expect(dialog).toContainText("What agents Fix the HUD resize starts run on");
  // Every launchable provider, prefilled: the config's defaults, and Codex at xhigh.
  await expect(dialog.getByRole("region")).toHaveText([/^Claude/, /^Codex/, /^OMP/, /^OpenCode/]);
  expect(await segments(dialog, "Claude model")).toEqual({ options: ["Default (sonnet)", "opus", "sonnet", "haiku", "Other…"], on: "Default (sonnet)" });
  expect((await segments(dialog, "Claude effort")).on).toBe("Default (high)");
  expect(await segments(dialog, "Codex model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect((await segments(dialog, "Codex effort")).on).toBe("xhigh");
  await expect(dialog.getByRole("radiogroup", { name: "OpenCode effort" })).toHaveCount(0);
  // A pick sets that provider's whole pair at once.
  await dialog.getByRole("radiogroup", { name: "Claude model" }).getByRole("radio", { name: "opus" }).click();
  await expect.poll(teamChoiceSets).toEqual([{ topic: "t2", provider: "claude", model: "opus" }]);
  await dialog.getByRole("radiogroup", { name: "Claude effort" }).getByRole("radio", { name: "max" }).click();
  await expect.poll(async () => (await teamChoiceSets()).length).toBe(2);
  expect((await teamChoiceSets())[1]).toEqual({ topic: "t2", provider: "claude", model: "opus", effort: "max" });
  await expect(dialog.getByRole("radiogroup", { name: "Claude effort" }).getByRole("radio", { name: "max" })).toHaveAttribute("aria-checked", "true");
  // Default leaves both parts to the config.
  await dialog.getByRole("radiogroup", { name: "Codex effort" }).getByRole("radio", { name: "Default" }).click();
  await expect.poll(async () => (await teamChoiceSets()).length).toBe(3);
  expect((await teamChoiceSets())[2]).toEqual({ topic: "t2", provider: "codex" });
  // A typed model is set with Enter or Set, once it is one word.
  await dialog.getByRole("radiogroup", { name: "OMP model" }).getByRole("radio", { name: "Other…" }).click();
  const omp = dialog.getByLabel("OMP model name");
  await expect(omp).toBeFocused();
  await omp.fill("two words");
  await expect(dialog.getByRole("region", { name: "OMP" })).toContainText("A model name is one word.");
  await expect(dialog.getByRole("region", { name: "OMP" }).getByRole("button", { name: "Set" })).toBeDisabled();
  await omp.press("Enter");
  await omp.fill("gpt-5.5");
  await omp.press("Enter");
  await expect.poll(async () => (await teamChoiceSets()).length).toBe(4);
  expect((await teamChoiceSets())[3]).toEqual({ topic: "t2", provider: "omp", model: "gpt-5.5" });
  await expect(omp).toHaveValue("gpt-5.5");
  // Refused: the message shows, and the old values stay.
  await fetch(`${MOCK}/fail?request=agents.set_team_choice&message=${encodeURIComponent("That agent manages no team")}`);
  await dialog.getByRole("radiogroup", { name: "Claude effort" }).getByRole("radio", { name: "low" }).click();
  await expect(dialog.getByRole("region", { name: "Claude" }).getByRole("alert")).toHaveText("That agent manages no team");
  expect((await segments(dialog, "Claude effort")).on).toBe("max");
  await fetch(`${MOCK}/fail?request=agents.set_team_choice&clear`);
  await dialog.getByRole("button", { name: "Close" }).click();
  // From its row, the server's choices again.
  await row(page, "Fix the HUD resize").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Team model & effort…" }).click();
  expect((await segments(dialog, "Claude model")).on).toBe("opus");
  expect((await segments(dialog, "Claude effort")).on).toBe("max");
  expect((await segments(dialog, "Codex effort")).on).toBe("Default");
  await expect(dialog.getByLabel("OMP model name")).toHaveValue("gpt-5.5");
  await dialog.getByRole("button", { name: "Close" }).click();
  // Only a manager has one.
  await row(page, "Checkout copy").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Team model & effort…" })).toHaveCount(0);
});

test("finds a project by name or folder from the keyboard, most recently used first", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  const find = dialog.getByRole("combobox", { name: "Find a project" });
  await expect(find).toBeFocused();
  const names = dialog.locator(".project-option__name");
  const highlighted = dialog.getByRole("option", { selected: true }).locator(".project-option__name");
  // The server's order, never alphabetical.
  await expect(names.first()).toHaveText("muxscope");
  expect((await names.allTextContents()).slice(0, 4)).toEqual(["muxscope", "peak-coach", "homelab", "dot"]);
  await expect(dialog.getByRole("option", { name: /^peak-coach/ })).toContainText("~/projects/peak-coach");
  await expect(dialog.getByRole("option", { name: /^peak-coach/ })).toContainText("1 live");
  // Names starting with it, then names with it, then folders.
  await find.fill("CO");
  await expect(names).toHaveText(["coffee-roaster", "muxscope", "peak-coach"]);
  await expect(highlighted).toHaveText("coffee-roaster");
  await find.fill("infra");
  await expect(names).toHaveText(["homelab", "router-firmware"]);
  await find.fill("~/notes");
  await expect(names).toHaveText(["kernel-notes", "recipes"]);
  await find.fill("co");
  await find.press("ArrowDown");
  await find.press("ArrowDown");
  await find.press("ArrowDown");
  await expect(highlighted).toHaveText("peak-coach");
  await find.press("ArrowUp");
  await expect(highlighted).toHaveText("muxscope");
  await expect(find).toHaveAttribute("aria-activedescendant", (await dialog.getByRole("option", { selected: true }).getAttribute("id"))!);
  await find.press("ArrowDown");
  await find.press("Enter");
  await expect(page.locator(".toast")).toContainText("Starting an agent in peak-coach");
  expect((await launched()).map((l) => l.project)).toEqual(["peak-coach"]);
  // For a manager, Enter picks where it starts, and only Start manager starts it.
  // Exactly: the agent just started is a chat called New agent, with its own buttons.
  await page.getByRole("button", { name: "New agent", exact: true }).click();
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" }).click();
  await find.fill("rout");
  await find.press("Enter");
  await expect(dialog.getByRole("option", { name: /^router-firmware/ })).toHaveAttribute("aria-selected", "true");
  await expect(dialog).toBeVisible();
  expect(await launched()).toHaveLength(1);
});

test("a machine agent carries its machine's badge on its row, chat, history, overview, and canvas window, dimmed with its state while the machine takes no input", async ({ page }) => {
  await open(page, "#/", terminalView);
  const badge = (scope: ReturnType<Page["locator"]>, name: string) => scope.getByRole("img", { name, exact: true });
  // Local agents have none.
  await expect(row(page, "Checkout copy").locator(".machine-mark")).toHaveCount(0);
  await expect(badge(row(page, "Pantry sync"), "Machine groceries")).toBeVisible();
  // A running machine's agent has a screen, though it has no host pane.
  const pantry = canvasWindow(page, "Pantry sync");
  await expect(badge(pantry, "Machine groceries")).toBeVisible();
  await expect(pantry.getByLabel("Terminal screen")).toBeVisible();
  // A stopped machine's conversation is exited, its badge dimmed with the state.
  const ended = page.getByRole("main", { name: "Overview" }).getByRole("region", { name: "Recently ended" });
  await expect(badge(ended, "Machine garden, stopped")).toBeVisible();
  await expect(badge(ended, "Machine garden, stopped")).toHaveClass(/is-down/);
  await expect(badge(ended, "Machine garden, stopped")).toContainText("stopped");
  await page.getByRole("radio", { name: "History" }).click();
  const watering = page.locator(".sidebar .row--history", { hasText: "Watering plan" });
  await expect(badge(watering, "Machine garden, stopped")).toBeVisible();
  // Out of reach: its last state stays, dimmed, and its window shows what it last said instead of a screen.
  await fetch(`${MOCK}/machine?name=groceries&state=unreachable`);
  const history = page.locator(".sidebar .row--history", { hasText: "Pantry sync" });
  await expect(badge(history, "Machine groceries, unreachable")).toBeVisible();
  await expect(badge(pantry, "Machine groceries, unreachable")).toBeVisible();
  await expect(pantry.getByText("Machine unreachable · latest messages")).toBeVisible();
  await expect(pantry.getByLabel("Terminal screen")).toHaveCount(0);
  await page.goto("/#/topic/t9");
  const chat = page.getByRole("main", { name: "Pantry sync" });
  await expect(badge(chat.locator(".chat__head"), "Machine groceries, unreachable")).toBeVisible();
  await fetch(`${MOCK}/machine?name=groceries&state=running`);
  await expect(badge(chat.locator(".chat__head"), "Machine groceries")).toBeVisible();
});

test("a machine refusal shows the worker's sentence where it was asked, never as something to retry", async ({ page }) => {
  await open(page, "#/topic/t9");
  await fetch(`${MOCK}/machine?name=groceries&state=stopped`);
  const chat = page.getByRole("main", { name: "Pantry sync" });
  await expect(chat.getByRole("img", { name: "Machine groceries, stopped" })).toBeVisible();
  await page.getByLabel("Message", { exact: true }).fill("Restock the list");
  await page.keyboard.press("Enter");
  const mine = chat.locator(".message--owner", { hasText: "Restock the list" });
  await expect(mine).toContainText("The machine groceries is stopped. Resume the conversation to start it.");
  await expect(mine.getByText("Retry")).toHaveCount(0);
  await expect(mine.getByRole("button", { name: "Send again" })).toHaveCount(0);
  await mine.locator(".bubble").click({ button: "right", position: { x: 6, y: 6 } });
  await expect(page.getByRole("menuitem", { name: "Send again" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Discard" }).click();
  await expect(mine).toHaveCount(0);
  // A menu action refused the same way says why, with nothing about it maybe having happened.
  const sentence = "The machine groceries is out of reach; nothing was sent.";
  await fetch(`${MOCK}/fail?request=agents.keep&reason=machine_unreachable&message=${encodeURIComponent(sentence)}`);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText(sentence);
});

// MARK: The projects view

const countsOf = (scope: ReturnType<Page["locator"]>) => scope.locator(".state-counts").first();
const projectRow = (page: Page, name: string) => page.locator(".sidebar .project-row").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${name.replace(".", "\\.")}$`) }) });

test("counts each project's agents by state beside its name in the tree, and starts an agent there from its +", async ({ page }) => {
  await open(page);
  const muxscope = projectGroup(page, "muxscope");
  // What needs the owner first; exited chats and history's exited conversations after.
  await expect(countsOf(muxscope.locator(".project"))).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  await expect(countsOf(muxscope.locator(".project")).locator(".state-dot")).toHaveCount(5);
  await expect(countsOf(projectGroup(page, "acme-art.shop").locator(".project"))).toHaveAttribute("aria-label", "2 ready, 1 exited");
  await muxscope.getByRole("button", { name: "Start an agent in muxscope" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  // That project alone, with Start: one press starts it.
  await expect(dialog.getByRole("option")).toHaveCount(1);
  await expect(dialog.getByRole("option", { selected: true })).toContainText("muxscope");
  // An agent or a manager, as from the main button.
  await expect(dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" })).toBeVisible();
  await dialog.getByRole("button", { name: "Start the agent in muxscope" }).click();
  await expect(page.locator(".toast")).toContainText("Starting an agent in muxscope");
  expect((await launched()).map((l) => l.project)).toEqual(["muxscope"]);
});

test("lists projects with their agents by state, remembered, and opens one to its agents and back", async ({ page }) => {
  await open(page);
  const layout = page.getByRole("radiogroup", { name: "Layout" });
  await expect(layout.getByRole("radio", { name: "Tree" })).toHaveAttribute("aria-checked", "true");
  await layout.getByRole("radio", { name: "Projects" }).click();
  // The tree's order, then projects only history knows, then those only a muxscope.toml names.
  const names = page.locator(".sidebar .project-row .row__title");
  await expect(names).toHaveText(["muxscope", "peak-coach", "groceries", "acme-art.shop", "garden", "docs-site", "billing", "recipes", "shop", "api"]);
  await expect(countsOf(projectRow(page, "muxscope"))).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  // Only exited conversations: a chat, or history alone.
  await expect(countsOf(projectRow(page, "garden"))).toHaveAttribute("aria-label", "1 exited");
  await expect(countsOf(projectRow(page, "recipes"))).toHaveAttribute("aria-label", "1 exited");
  // A manager's members count with it, as the tree lists them, at every level: Docs lead, its two, and its sub-manager's two.
  await expect(countsOf(projectRow(page, "docs-site"))).toHaveAttribute("aria-label", "5 ready");
  // Unread messages stay visible on the project.
  await expect(projectRow(page, "muxscope").locator(".unread-badge, .badge").first()).toBeVisible();
  await expect(page.locator(".sidebar .row--member")).toHaveCount(0);
  // This device remembers the view.
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(layout.getByRole("radio", { name: "Projects" })).toHaveAttribute("aria-checked", "true");
  // A search finds projects by name.
  const search = page.getByRole("searchbox", { name: "Search projects" });
  await search.fill("SHOP");
  await expect(names).toHaveText(["acme-art.shop"]);
  await search.fill("");
  // Entered: its agents as the tree lists them, live first, then exited.
  await projectRow(page, "muxscope").locator(".row__link").click();
  const agents = page.locator(".sidebar").getByRole("region", { name: "muxscope", exact: true });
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
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await expect(titles.first()).toHaveText("Release notes");
  // Back to the projects.
  await page.getByRole("button", { name: "Back to projects" }).click();
  await expect(names.first()).toHaveText("muxscope");
  // A + on a project starts an agent there.
  await projectRow(page, "docs-site").getByRole("button", { name: "Start an agent in docs-site" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("option")).toHaveText([/^docs-site/]);
  // A manager starts there too, the project already chosen.
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" }).click();
  await expect(dialog.getByRole("option", { name: /^docs-site/ })).toHaveAttribute("aria-selected", "true");
  await expect(dialog.getByRole("button", { name: "Start manager" })).toBeEnabled();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  // The tree, as before.
  await layout.getByRole("radio", { name: "Tree" }).click();
  await expect(projectGroup(page, "muxscope").locator(".row--member")).toHaveCount(2);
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
  await expect(page.locator(".sidebar").getByRole("region", { name: "peak-coach", exact: true }).locator(".row__title").first()).toHaveText("Training coach");
  await fetch(`${MOCK}/ask?topic=t7&question=release`);
  await page.getByRole("button", { name: "Back to projects" }).click();
  await expect(projectRow(page, "peak-coach")).toHaveClass(/needs-you/);
  await expect(countsOf(projectRow(page, "peak-coach"))).toHaveAttribute("aria-label", "1 question waiting, 1 exited");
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
