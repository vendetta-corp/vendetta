// The web client against the mock endpoint: wp-chat's parity items (Share, Resend, and the home's).
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, sentFrames } from "./helpers";


/** A stand-in system share sheet that records what it was given. */
async function shareSheet(page: Page) {
  await page.addInitScript(() => {
    (window as unknown as { shared: unknown[] }).shared = [];
    Object.defineProperty(navigator, "share", {
      configurable: true,
      value: (data: unknown) => {
        (window as unknown as { shared: unknown[] }).shared.push(data);
        return Promise.resolve();
      },
    });
  });
}
const shared = (page: Page) => page.evaluate(() => (window as unknown as { shared: unknown[] }).shared);

test("shares a message's text and the Reader's through the system sheet", async ({ page }) => {
  await shareSheet(page);
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  // Read as shown, while hovered: a row left off its hover is laid out again
  // at the next frame (content-visibility), and innerText reads nothing before it.
  const text = await message.locator(".bubble").first().innerText();
  await message.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Share" }).click();
  expect((await shared(page)) as { text: string }[]).toHaveLength(1);
  expect(((await shared(page)) as { text: string }[])[0].text).toContain("Almost yours");
  await message.hover();
  await message.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Open in reader" }).click();
  const reader = page.getByRole("dialog", { name: "Message" });
  await reader.getByRole("button", { name: "Share" }).click();
  expect(await shared(page)).toHaveLength(2);
  expect(((await shared(page)) as { text: string }[])[1]).toEqual(((await shared(page)) as { text: string }[])[0]);
  expect(text).toContain("Almost yours");
});

test("offers no Share where the browser has no share sheet", async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, "share", { configurable: true, value: undefined }));
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "More actions" }).click();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Share" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Open in reader" }).click();
  await expect(page.getByRole("dialog", { name: "Message" }).getByRole("button", { name: "Share" })).toHaveCount(0);
});

test("resends a dropped prompt from the message menu, only while the chat takes one", async ({ page }) => {
  const frames = sentFrames(page, ["send"]);
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Shorter please" });
  // The mock reads it 1.3 s after it arrives; the page's own work on a busy machine comes on top.
  await expect(mine.locator(".receipt")).toHaveText("Read", { timeout: 15_000 });
  // The prompt runs a turn: its answer moves the chat, and its end sets the chat idle,
  // which would undo the question asked below. Both come before anything else.
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.getByText("Here is my answer to")).toBeVisible({ timeout: 15_000 });
  // The row's actions take a click only while it is hovered: a row that moves
  // from under the pointer before the click is hovered again.
  const menu = () =>
    expect(async () => {
      await mine.hover();
      await mine.getByRole("button", { name: "More actions" }).click({ timeout: 2000 });
    }).toPass({ timeout: 15_000 });
  // Read: nothing to resend.
  await menu();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Resend" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await fetch(`${MOCK}/receipt?topic=t4&receipt=dropped`);
  await expect(mine.locator(".receipt--dropped")).toContainText("Not delivered");
  // A question open takes no prompt: the menu offers no Resend.
  await fetch(`${MOCK}/ask?topic=t4`);
  await expect(mine.locator(".receipt__resend")).toBeDisabled();
  await expect(chat.getByRole("button", { name: "Cancel" }).first()).toBeVisible();
  await menu();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Resend" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await chat.getByRole("button", { name: "Cancel" }).first().click();
  await expect(mine.locator(".receipt__resend")).toBeEnabled();
  await menu();
  await page.getByRole("menuitem", { name: "Resend" }).click();
  await expect(page.locator(".message--owner", { hasText: "Shorter please" })).toHaveCount(2);
  await expect.poll(() => frames.filter((f) => f.text === "Shorter please").length).toBe(2);
});

test("a refused message's mark shows why, and Escape closes it", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/fail?request=prompt&message=${encodeURIComponent("The agent is waiting on an approval in its terminal.")}`);
  await page.getByLabel("Message", { exact: true }).fill("Ship it");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Ship it" });
  const mark = mine.getByRole("button", { name: "Not taken" });
  await expect(mark).toBeVisible();
  await expect(mark).toHaveAttribute("aria-expanded", "false");
  await mark.click();
  const why = mine.getByRole("note");
  await expect(why).toContainText("The agent is waiting on an approval in its terminal.");
  await expect(mark).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("Escape");
  await expect(why).toHaveCount(0);
  await expect(mark).toBeFocused();
  // Escape went to the mark alone: the chat stays open.
  await expect(page).toHaveURL(/#\/topic\/t4/);
  // From the keyboard too.
  await page.keyboard.press("Enter");
  await expect(why).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(why).toHaveCount(0);
  await fetch(`${MOCK}/fail?request=prompt&clear`);
});

test("a refused message's mark says Not taken and sends it again from there", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/fail?request=prompt&message=${encodeURIComponent("The agent is busy.")}`);
  await page.getByLabel("Message", { exact: true }).fill("Try later");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Try later" });
  await mine.getByRole("button", { name: "Not taken" }).click();
  const why = mine.getByRole("note");
  await expect(why.getByText("Not taken", { exact: true })).toBeVisible();
  await expect(why).toContainText("The agent is busy.");
  await fetch(`${MOCK}/fail?request=prompt&clear`);
  await why.getByRole("button", { name: "Send again" }).click();
  await expect(why).toHaveCount(0);
  await expect(mine).toHaveCount(2);
  await expect(mine.last().getByLabel("Not taken")).toHaveCount(0);
  await expect(page.getByRole("main").getByText("Here is my answer to Try later.")).toBeVisible();
});

/** The `create` arguments the mock took, in order. */
async function launched(): Promise<Record<string, unknown>[]> {
  return (await fetch(`${MOCK}/launches`)).json();
}
const projectGroup = (page: Page, name: string) => page.locator(".sidebar").getByRole("region", { name, exact: true });

test("a project's + opens the new chat screen on that project, and its menu finds any other", async ({ page }) => {
  await open(page);
  await projectGroup(page, "acme-art.shop").getByRole("button", { name: "Start an agent in acme-art.shop" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  const project = screen.getByRole("button", { name: /^Project: / });
  await expect(project).toHaveAccessibleName("Project: acme-art.shop");
  await project.click();
  const options = screen.getByRole("option");
  expect(await options.count()).toBeGreaterThan(10);
  await expect(screen.getByRole("option", { name: /^acme-art\.shop/ })).toHaveAttribute("aria-selected", "true");
  // A search finds any project.
  await screen.getByRole("textbox", { name: "Find a project" }).fill("garden");
  await expect(options).toHaveText([/^garden-planner/]);
  await options.first().click();
  await expect(project).toHaveAccessibleName("Project: garden-planner");
  await screen.getByRole("textbox", { name: "First message" }).fill("Plan the beds");
  await screen.getByRole("button", { name: "Start in garden-planner" }).click();
  await expect.poll(async () => (await launched()).map((l) => l.project)).toEqual(["garden-planner"]);
});

test("a project's page starts an agent there", async ({ page }) => {
  await open(page, "#/project/acme-art.shop");
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const screen = page.getByRole("dialog", { name: "New chat" });
  await screen.getByRole("textbox", { name: "First message" }).fill("Check the cart");
  await screen.getByRole("button", { name: "Start in acme-art.shop" }).click();
  await expect.poll(async () => (await launched()).map((l) => l.project)).toEqual(["acme-art.shop"]);
});

test("a project's page searches its agents and earlier conversations by name", async ({ page }) => {
  await open(page, "#/project/vendetta");
  const screen = page.getByRole("main", { name: "vendetta" });
  const search = screen.getByRole("searchbox", { name: "Search vendetta" });
  const titles = screen.locator(".row__title");
  await expect(titles.first()).toBeVisible();
  await expect(screen.getByRole("status", { name: "Loading earlier conversations" })).toHaveCount(0);
  const resume = screen.getByRole("region", { name: "Resume" });
  await expect(resume.locator(".row__title", { hasText: "Flaky test triage" })).toBeVisible();
  const before = await titles.count();
  // An earlier conversation is found by its name too, in any case.
  await search.fill("flaky");
  await expect(titles).toHaveText(["Flaky test triage"]);
  await expect(screen.getByRole("region", { name: "Agents" })).toHaveCount(0);
  // A member that matches shows beneath its manager.
  await search.fill("PARITY");
  await expect(screen.getByRole("region", { name: "Agents" }).locator(".row__title")).toHaveText(["Fix the HUD resize", "Web client parity"]);
  expect(await titles.count()).toBeLessThan(before);
  // Nothing matches: says so.
  await search.fill("zzz");
  await expect(screen.getByText("No agent in vendetta matches “zzz”.")).toBeVisible();
  await expect(titles).toHaveCount(0);
  // Escape clears it.
  await search.press("Escape");
  await expect(search).toHaveValue("");
  await expect(titles).toHaveCount(before);
});

async function fireAlert(topic: string, text: string, sound = "ping") {
  expect((await fetch(`${MOCK}/alert?${new URLSearchParams({ topic, text, sound, age: "0" })}`)).ok).toBe(true);
}

test("an alert outside its chat shows a banner tinted by its sound that opens the chat", async ({ page }) => {
  await open(page, "#/topic/t4");
  const banner = page.locator(".alert-banner");
  await fireAlert("t7", "Start set 4", "alarm");
  // The page applies what it was just sent before this alert: on a busy machine that takes a while.
  await expect(banner).toHaveAccessibleName("Alert from Training coach: Start set 4", { timeout: 15_000 });
  await expect(banner).toHaveClass(/alert-banner--alarm/);
  await expect(banner.locator(".alert-banner__chat")).toHaveText("Training coach");
  await expect(banner.locator(".alert-banner__body")).toHaveText("Start set 4");
  // Never the plain toast.
  await expect(page.locator(".toast")).toHaveCount(0);
  // Each sound its own tint, on its bell.
  const tints: string[] = [];
  for (const sound of ["ping", "chime", "bell", "alarm"]) {
    await fireAlert("t7", `A ${sound}`, sound);
    await expect(banner).toHaveClass(new RegExp(`alert-banner--${sound}`));
    tints.push(await banner.locator(".alert-banner__icon").evaluate((el) => getComputedStyle(el).color));
  }
  expect(new Set(tints).size).toBe(4);
  // A tap opens the chat, and the banner goes.
  await banner.click();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await expect(banner).toHaveCount(0);
  // In its own chat, the alert is in the list, not a banner.
  await fireAlert("t7", "Water break");
  await expect(page.getByRole("group", { name: "Alert" }).filter({ hasText: "Water break" })).toBeVisible();
  await page.waitForTimeout(300);
  await expect(banner).toHaveCount(0);
});

test("the alert banner goes after 8 seconds, or at once when swiped up", async ({ page }) => {
  await open(page, "#/topic/t4");
  const banner = page.locator(".alert-banner");
  // When the banner came and went, by the page's clock: a slow page or test runner moves neither.
  await page.evaluate(() => {
    const seen: { shown?: number; gone?: number } = ((window as unknown as { banner: typeof seen }).banner = {});
    new MutationObserver(() => {
      const there = !!document.querySelector(".alert-banner");
      if (there && seen.shown === undefined) seen.shown = performance.now();
      if (!there && seen.shown !== undefined && seen.gone === undefined) seen.gone = performance.now();
    }).observe(document.body, { childList: true, subtree: true });
  });
  await fireAlert("t7", "Back to work", "chime");
  // The page applies what it was just sent before this alert: on a busy machine that takes a while.
  await expect(banner).toBeVisible({ timeout: 15_000 });
  const shown = () => page.evaluate(() => (window as unknown as { banner: { shown?: number; gone?: number } }).banner);
  await expect.poll(async () => (await shown()).gone, { timeout: 15_000 }).toBeDefined();
  const { shown: from, gone: to } = await shown();
  // 8 s from the alert's arrival; drawing it took a moment of that.
  expect(to! - from!).toBeGreaterThan(7500);
  expect(to! - from!).toBeLessThan(9000);
  await expect(banner).toHaveCount(0);
  // A swipe up dismisses it without opening the chat.
  await fireAlert("t7", "Next set now", "bell");
  await expect(banner).toBeVisible();
  const box = (await banner.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2 - 20, { steps: 4 });
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2 - 40, { steps: 4 });
  await page.mouse.up();
  await expect(banner).toHaveCount(0);
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  // A small move is still a tap.
  await fireAlert("t7", "One more", "ping");
  const again = (await banner.boundingBox())!;
  await page.mouse.move(again.x + again.width / 2, again.y + again.height / 2);
  await page.mouse.down();
  await page.mouse.move(again.x + again.width / 2 + 3, again.y + again.height / 2 - 4);
  await page.mouse.up();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
});

test("History offers Keep on a conversation, never on the Master's", async ({ page }) => {
  await open(page);
  await fetch(`${MOCK}/master-history`);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  await page.getByRole("radio", { name: "History" }).click();
  const rowOf = (title: string) => page.locator(".sidebar .row").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });
  const master = rowOf("Master");
  await expect(master).toBeVisible();
  await master.click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Open chat" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Keep", exact: true })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await rowOf("Release notes").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Keep", exact: true })).toBeVisible();
});

test("an on-demand schedule's next run says when it runs, and a reusing one says Same agent", async ({ page }) => {
  await open(page, "#/schedules");
  await page.getByRole("button", { name: "New schedule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByPlaceholder("daily-health-check").fill("standup");
  await dialog.getByRole("radio", { name: "On demand" }).click();
  await dialog.getByRole("radio", { name: "Same agent each time" }).click();
  await dialog.getByLabel("Provider").selectOption("codex");
  await dialog.getByLabel("Folder").fill("/home/me/projects/vendetta");
  await dialog.getByPlaceholder("What the agent should do").fill("Summarize what changed.");
  await dialog.getByRole("button", { name: "Add" }).click();
  const row = page.locator(".schedule-row", { hasText: "standup" });
  await expect(row.locator(".schedule-row__details")).toContainText("Same agent");
  // A schedule that starts a new agent each time says nothing of the kind.
  await expect(page.locator(".schedule-row", { hasText: "daily-health-check" })).toBeVisible();
  await expect(page.locator(".schedule-row", { hasText: "daily-health-check" })).not.toContainText("Same agent");
  await row.click();
  const next = page.locator(".schedule-detail dl > div", { hasText: "Next run" });
  await expect(next.locator("dd")).toHaveText("When run by hand or a webhook");
});

test("a message's menu stays open and with its message while the agent replies", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Shorter please" });
  // The turn it starts ends first, so what moves the chat comes once the menu is open, however slow the page.
  // The mock answers 2.2 to 3.1 s after the prompt; the page's own work on a busy machine comes on top.
  await expect(page.locator(".message--agent", { hasText: "second point" })).toBeVisible({ timeout: 15_000 });
  await mine.click({ button: "right" });
  const menu = page.locator(".menu-layer");
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  const gap = async () => (await menu.boundingBox())!.y - (await mine.boundingBox())!.y;
  const before = await gap();
  const rowWas = (await mine.boundingBox())!.y;
  // A reply moves the chat up under the open menu.
  const said = await fetch(`${MOCK}/say?topic=t4&text=${encodeURIComponent("One more thing.\n\n- a third point\n- a fourth point\n- a fifth point")}`);
  expect(said.ok).toBe(true);
  await expect(page.locator(".message--agent", { hasText: "a fifth point" })).toBeVisible();
  await expect.poll(async () => (await mine.boundingBox())!.y).toBeLessThan(rowWas - 50);
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect.poll(gap).toBeCloseTo(before, 0);
  // And still acts on its message.
  await page.getByRole("menuitem", { name: "Reply" }).click();
  await expect(page.locator(".composer__reply")).toContainText("Shorter please");
});

test("the alert banner shows over the media viewer, and a tap leaves the viewer for the chat", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.locator(".tile").first().click();
  const viewer = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(viewer).toBeVisible();
  await fireAlert("t7", "Start set 4", "bell");
  const banner = page.locator(".alert-banner");
  await expect(banner).toBeVisible();
  await banner.click();
  await expect(viewer).toHaveCount(0);
  await expect(page).toHaveURL(/#\/topic\/t7$/);
});
