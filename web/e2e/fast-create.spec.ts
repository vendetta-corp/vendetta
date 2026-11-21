// A new agent's chat opens as soon as Create replies, and shows its start until the agent
// is ready, played by the mock from fixtures/kit/fast_create.json: each phase, Retry, the
// composer queuing meanwhile, leaving and coming back, and Delete while it starts.
import { type Page, expect } from "@playwright/test";
import { MOCK, agentsSent, newChatScreen, open, projectGroup, sentFrames, startNewChat, test } from "./helpers";

/** With `START_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.START_SHOTS;
  if (!dir) return;
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${dir}/${name}.png` });
}

/** The next starts' script: a fixture scenario, ms between its frames, a phase it stays in, and how long ago each phase began. */
async function script(params: Record<string, string | number>) {
  const query = new URLSearchParams(Object.entries(params).map(([k, v]) => [k, String(v)]));
  expect((await fetch(`${MOCK}/start?${query}`)).ok).toBe(true);
}

const card = (page: Page) => page.locator(".chat .start");
const chatOf = (page: Page) => page.locator("main.chat");

async function create(page: Page, text = "Fix the failing test") {
  await page.locator(".sidebar__head, .dock").getByRole("button", { name: "New agent" }).first().click();
  await startNewChat(page, { project: "dot", provider: "Claude", text });
  await expect(newChatScreen(page)).toHaveCount(0);
}

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1440, height: 900 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`opens the chat at once with the first message waiting, then each phase until ready (${size.name})`, async ({ page }) => {
      await open(page);
      // Each phase holds until the test moves it on, so none passes unseen.
      await script({ scenario: "ready", step: 200, hold: "launching" });
      await create(page);
      // Open at once, before the agent takes input: the owner's message waiting under the start.
      await expect(page).toHaveURL(/#\/topic\/t\w+$/);
      const owner = chatOf(page).locator(".bubble--owner").last();
      await expect(owner).toHaveText("Fix the failing test");
      await expect(card(page)).toHaveAttribute("data-phase", "launching");
      await expect(card(page).getByRole("status")).toHaveText("Starting the agent…");
      await expect(chatOf(page).locator(".chat__head .chat__state")).toHaveText("Starting the agent…");
      await shot(page, `start-launching-${size.name}`);
      await script({ step: 200, hold: "waiting", go: 1 });
      await expect(card(page)).toHaveAttribute("data-phase", "waiting");
      await expect(card(page).getByRole("status")).toHaveText("Waiting for the agent to take input…");
      // The trust dialog in its terminal: what it asks.
      await script({ step: 200, hold: "needs_you", go: 1 });
      await expect(card(page)).toHaveAttribute("data-phase", "needs_you");
      await expect(card(page).getByRole("status")).toHaveText("Answer the prompt in its terminalClaude asks whether to trust this folder.");
      // Ready: the start goes, the message is read, and the agent answers.
      await script({ step: 200, go: 1 });
      await expect(card(page)).toHaveCount(0, { timeout: 10_000 });
      await expect(chatOf(page).locator(".bubble--agent, .message--agent").last()).toContainText("On it.", { timeout: 5000 });
      await expect(chatOf(page).locator(".chat__head .chat__state")).not.toHaveText(/Starting/);
    });

    test(`needs you in the terminal, with its reason and its terminal a click away (${size.name})`, async ({ page }) => {
      await open(page);
      await script({ scenario: "ready", step: 300, hold: "needs_you" });
      await create(page);
      await expect(card(page)).toHaveAttribute("data-phase", "needs_you");
      await expect(card(page).locator(".start__title")).toHaveText("Answer the prompt in its terminal");
      await expect(card(page).locator(".start__detail")).toHaveText("Claude asks whether to trust this folder.");
      await expect(card(page)).toHaveClass(/tone-ask/);
      await expect(card(page).locator(".start-mark .spin")).toBeVisible();
      await shot(page, `start-needs-you-${size.name}`);
      // Its terminal, read while it starts.
      await card(page).getByRole("button", { name: "Open terminal" }).click();
      await expect(page.getByRole("dialog", { name: "Terminal" }).or(page.locator(".inspector")).first().getByLabel("Terminal snapshot")).toContainText("bun test");
    });

    test(`says when a start takes longer than usual (${size.name})`, async ({ page }) => {
      await open(page);
      // The phase began 25 s ago: longer than the kit's 20 s.
      await script({ scenario: "starting", age: 25_000 });
      await create(page);
      await expect(card(page).locator(".start__title")).toHaveText("Starting the agent…");
      await expect(card(page).locator(".start__detail")).toHaveText("This is taking longer than usual.");
      await shot(page, `start-slow-${size.name}`);
    });

    test(`a failed start says why and Retry starts it again in the same chat (${size.name})`, async ({ page }) => {
      const retries = agentsSent(page, "retry");
      await open(page);
      await script({ scenario: "failed", step: 300 });
      await create(page);
      const url = page.url();
      await expect(card(page)).toHaveAttribute("data-phase", "failed");
      await expect(card(page).locator(".start__title")).toHaveText("The agent didn't start");
      await expect(card(page).locator(".start__detail")).toHaveText("The agent exited before it took input.");
      // No auto-delete countdown while it offers Retry, in its header or its row.
      await expect(chatOf(page).locator(".chat__deletes")).toHaveCount(0);
      await expect(page.locator(".row", { hasText: /New claude/i }).locator(".row__deletes")).toHaveCount(0);
      // The first message still waits for the retry.
      await expect(chatOf(page).locator(".bubble--owner").last()).toHaveText("Fix the failing test");
      await shot(page, `start-failed-${size.name}`);
      await script({ step: 900 });
      await card(page).getByRole("button", { name: "Retry" }).click();
      await expect.poll(() => retries).toEqual([{ topic: url.split("/").pop() }]);
      await expect(card(page)).toHaveAttribute("data-phase", "launching");
      await expect(card(page).getByRole("button", { name: "Retry" })).toHaveCount(0);
      expect(page.url()).toBe(url);
      await expect(card(page)).toHaveCount(0, { timeout: 10_000 });
      await expect(chatOf(page).locator(".bubble--agent, .message--agent").last()).toContainText("On it.", { timeout: 5000 });
      await shot(page, `start-retried-ready-${size.name}`);
    });
  });
}

test("the composer queues while the agent starts, and the queue goes after its first turn", async ({ page }) => {
  const sends = sentFrames(page, ["send"]);
  await open(page);
  await script({ scenario: "ready", step: 300, hold: "waiting" });
  await create(page);
  await expect(card(page)).toHaveAttribute("data-phase", "waiting");
  const field = chatOf(page).getByRole("textbox", { name: "Queue a message" });
  await expect(field).toBeVisible();
  // No Send while it starts: Queue, which Enter presses too.
  await field.fill("Then run the linter");
  await expect(chatOf(page).getByRole("button", { name: "Send", exact: true })).toHaveCount(0);
  await expect(chatOf(page).getByRole("button", { name: "Attach" })).toHaveCount(0);
  await expect(chatOf(page).getByRole("button", { name: "Queue", exact: true })).toBeEnabled();
  await page.keyboard.press("Enter");
  await expect(chatOf(page).getByRole("button", { name: /^1 queued Then run the linter/ })).toBeVisible();
  await field.fill("And the formatter");
  await chatOf(page).getByRole("button", { name: "Queue", exact: true }).click();
  await expect(chatOf(page).getByRole("button", { name: /^2 queued/ })).toBeVisible();
  await shot(page, "start-queued-desktop");
  // Nothing was sent: the queue holds both, and goes on once the agent's first turn is done.
  expect(sends).toEqual([]);
  await script({ step: 300, go: 1 });
  await expect(chatOf(page).locator(".bubble--owner", { hasText: "Then run the linter" })).toBeVisible({ timeout: 15_000 });
});

test("leaving a starting chat keeps it starting in the list, and coming back shows it", async ({ page }) => {
  await open(page);
  await script({ scenario: "ready", step: 300, hold: "needs_you" });
  await create(page);
  await expect(card(page)).toHaveAttribute("data-phase", "needs_you");
  // Escape leaves the message box, then the chat.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(page).not.toHaveURL(/#\/topic\//);
  const dot = projectGroup(page, "dot");
  const starting = dot.locator(".row", { hasText: /New claude/i });
  await expect(starting.locator(".row__status")).toHaveText("Answer the prompt in its terminal");
  await expect(starting.locator(".row__status")).toHaveAttribute("data-phase", "needs_you");
  await shot(page, "start-row-desktop");
  await starting.click();
  await expect(card(page)).toHaveAttribute("data-phase", "needs_you");
});

test("the list row shows each start as its chat words it", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page);
  await script({ scenario: "failed", step: 300 });
  await create(page, "Look at the logs");
  await expect(card(page)).toHaveAttribute("data-phase", "failed");
  // Back to the projects, and into the new agent's.
  await page.goBack();
  await page.locator('a[href="#/project/dot"]').first().click();
  const starting = page.locator(".row", { hasText: /New claude/i }).first();
  await expect(starting.locator(".row__status")).toHaveText("The agent didn't start");
  await expect(starting.locator(".row__status")).toHaveClass(/tone-alarm/);
  await shot(page, "start-row-failed-phone");
});

test("Delete removes a starting chat at once, and its first message never goes", async ({ page }) => {
  await open(page);
  await script({ scenario: "ready", step: 300, hold: "waiting" });
  await create(page);
  await expect(card(page)).toHaveAttribute("data-phase", "waiting");
  const topic = page.url().split("/").pop()!;
  // No Stop or Interrupt while it starts; Delete ends it.
  await chatOf(page).locator(".chat__head").getByRole("button", { name: "More" }).click();
  await expect(page.getByRole("menuitem", { name: "Delete agent and chat" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: /^(Stop agent|Interrupt)$/ })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Delete agent and chat" }).click();
  await page.getByRole("dialog").getByRole("button", { name: /^Delete/ }).click();
  await expect.poll(async () => (await (await fetch(`${MOCK}/deletes`)).json()).map((d: { topic?: string }) => d.topic)).toContain(topic);
  await expect(page.locator(".sidebar .row", { hasText: /New claude/i })).toHaveCount(0);
  await expect(chatOf(page).getByText("This chat is gone")).toBeVisible();
});

test("a manager's chat opens at once and says the manager is starting", async ({ page }) => {
  await open(page, "#/project/homelab");
  await script({ scenario: "manager", step: 1500 });
  await page.getByRole("main", { name: "homelab" }).getByRole("button", { name: "New agent" }).first().click();
  const screen = newChatScreen(page);
  await screen.getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /Manager/ }).click();
  await screen.getByRole("textbox", { name: "Request" }).fill("Upgrade the cluster");
  await screen.getByRole("button", { name: "Start in homelab" }).click();
  await expect(card(page).locator(".start__title")).toHaveText("Starting the manager…");
  await expect(card(page)).toHaveCount(0, { timeout: 10_000 });
  await expect(chatOf(page).locator(".message").last()).toContainText("Upgrade the cluster");
});
