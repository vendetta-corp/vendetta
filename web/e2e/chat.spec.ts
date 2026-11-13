// The web client against the mock endpoint: wp-chat's parity items (Share, Resend, and the home's).
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** Opens the app on fresh fixtures. */
async function open(page: Page, route = "#/", prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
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
  await expect(mine.locator(".receipt")).toHaveText("Read");
  const menu = async () => {
    await mine.hover();
    await mine.getByRole("button", { name: "More actions" }).click();
  };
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
  await menu();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Resend" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "Cancel" }).first().click();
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

test("a project's + offers that project alone with Start, and Another Project… for the rest", async ({ page }) => {
  await open(page);
  await projectGroup(page, "acme-art.shop").getByRole("button", { name: "Start an agent in acme-art.shop" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  const options = dialog.getByRole("option");
  await expect(options).toHaveCount(1);
  await expect(options.first()).toContainText("acme-art.shop");
  await expect(options.first().locator(".project-option__start")).toHaveText("Start");
  await expect(dialog.getByRole("combobox", { name: "Find a project" })).toHaveValue("");
  // Another Project… lists the rest under it, the named one still on top with Start.
  await dialog.getByRole("button", { name: "Another Project…" }).click();
  await expect(dialog.getByRole("button", { name: "Another Project…" })).toHaveCount(0);
  await expect(options.first()).toContainText("acme-art.shop");
  expect(await options.count()).toBeGreaterThan(10);
  await expect(dialog.locator(".field__label").filter({ hasText: /^Project/ })).toHaveText("Project · acme-art.shop, or pick another");
  // A search finds any project; a tap on another starts it there at once.
  await dialog.getByRole("combobox", { name: "Find a project" }).fill("garden");
  await expect(options).toHaveText([/^garden-planner/]);
  await options.first().click();
  await expect(page.locator(".toast")).toContainText("Starting an agent in garden-planner");
  expect((await launched()).map((l) => l.project)).toEqual(["garden-planner"]);
});

test("a search from a project's + finds every project, not just that one", async ({ page }) => {
  await open(page);
  await projectGroup(page, "muxscope").getByRole("button", { name: "Start an agent in muxscope" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  await dialog.getByRole("combobox", { name: "Find a project" }).fill("re");
  await expect(dialog.getByRole("option").first()).toContainText("recipes");
  await expect(dialog.getByRole("button", { name: "Another Project…" })).toHaveCount(0);
  await dialog.getByRole("combobox", { name: "Find a project" }).fill("");
  await expect(dialog.getByRole("option")).toHaveCount(1);
  // Start in the footer starts the named one.
  await dialog.getByRole("button", { name: "Start the agent in muxscope" }).click();
  await expect(page.locator(".toast")).toContainText("Starting an agent in muxscope");
  expect((await launched()).map((l) => l.project)).toEqual(["muxscope"]);
});

test("a new manager's list starts with five projects and Show all, keeping the one chosen", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" }).click();
  const options = dialog.getByRole("option");
  await expect(options).toHaveCount(5);
  const all = dialog.getByRole("button", { name: /^Show all \d+ projects$/ });
  await expect(all).toBeVisible();
  const total = Number((await all.textContent())!.match(/\d+/)![0]);
  expect(total).toBeGreaterThan(6);
  // An agent's list is never short.
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Agent" }).click();
  await expect(options).toHaveCount(total);
  await expect(all).toHaveCount(0);
  // A project chosen past the first five stays in the short list.
  await dialog.getByRole("radiogroup", { name: "Type" }).getByRole("radio", { name: "Manager" }).click();
  await dialog.getByRole("combobox", { name: "Find a project" }).fill("recipes");
  await dialog.getByRole("option", { name: /^recipes/ }).click();
  await dialog.getByRole("combobox", { name: "Find a project" }).fill("");
  await expect(options).toHaveCount(6);
  await expect(options.last()).toContainText("recipes");
  await expect(options.last()).toHaveAttribute("aria-selected", "true");
  await expect(dialog.locator(".field__label").filter({ hasText: /^Project/ })).toHaveText("Project · recipes");
  await all.click();
  await expect(options).toHaveCount(total);
  await expect(all).toHaveCount(0);
  expect(await launched()).toEqual([]);
});

test("a project's page starts an agent there with one press", async ({ page }) => {
  await open(page, "#/project/acme-art.shop");
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  await expect(dialog.getByRole("option")).toHaveCount(1);
  await dialog.getByRole("option").first().click();
  await expect(page.locator(".toast")).toContainText("Starting an agent in acme-art.shop");
  expect((await launched()).map((l) => l.project)).toEqual(["acme-art.shop"]);
});

test("the overview lists each project with its agents that need you, work, and are ready, and opens it", async ({ page }) => {
  await open(page);
  const overview = page.getByRole("main", { name: "Overview" });
  const projects = overview.getByRole("region", { name: "Projects" });
  const muxscope = projects.getByRole("link", { name: /^muxscope/ });
  await expect(muxscope).toBeVisible();
  await expect(muxscope.locator(".state-counts")).toHaveAttribute("aria-label", /^\d+ need you(, \d+ working)?(, \d+ ready)?$/);
  // Only the states it has, each with its dot.
  const label = (await muxscope.locator(".state-counts").getAttribute("aria-label"))!;
  await expect(muxscope.locator(".state-count")).toHaveCount(label.split(", ").length);
  await muxscope.click();
  await expect(page).toHaveURL(/#\/project\/muxscope$/);
});

test("a project's page searches its agents and earlier conversations by name", async ({ page }) => {
  await open(page, "#/project/muxscope");
  const screen = page.getByRole("main", { name: "muxscope" });
  const search = screen.getByRole("searchbox", { name: "Search muxscope" });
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
  await expect(screen.getByText("No agent in muxscope matches “zzz”.")).toBeVisible();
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
  await expect(banner).toHaveAccessibleName("Alert from Training coach: Start set 4");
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
  await fireAlert("t7", "Back to work", "chime");
  await expect(banner).toBeVisible();
  await page.waitForTimeout(6500);
  await expect(banner).toBeVisible();
  await expect(banner).toHaveCount(0, { timeout: 3000 });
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
  await dialog.getByLabel("Folder").fill("/home/me/projects/muxscope");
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

test("the board's prompt box for an ended conversation offers Resume, as its window's menu does", async ({ page }) => {
  await open(page, "#/", { canvasMode: JSON.stringify("terminal") });
  await page.getByRole("button", { name: "Show ended agents" }).click();
  const coach = page.getByRole("main", { name: "Overview" }).getByRole("group", { name: "Personal coach", exact: true });
  await expect(coach).toHaveClass(/is-ended/);
  await coach.locator(".canvas-window__title").click();
  const prompt = page.getByRole("group", { name: "Prompt Personal coach" });
  await expect(prompt).toContainText("This conversation has ended.");
  await prompt.getByRole("button", { name: "Resume" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Resume Personal coach?" })).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();
});

test("Tidy asks first, and Cancel leaves the board as it was", async ({ page }) => {
  const tidies: unknown[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === "canvas_tidy") tidies.push(frame);
      } catch {}
    }),
  );
  await open(page);
  await page.getByRole("button", { name: "Tidy" }).click();
  const dialog = page.getByRole("dialog", { name: "Tidy the board?" });
  await expect(dialog).toContainText("Lays every window out again in its project’s frame, for every app. Undo puts them back.");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await page.waitForTimeout(300);
  expect(tidies).toEqual([]);
  await page.getByRole("button", { name: "Tidy" }).click();
  await dialog.getByRole("button", { name: "Tidy" }).click();
  await expect.poll(() => tidies.length).toBe(1);
});

test("a message's menu stays open and with its message while the agent replies", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Shorter please" });
  await expect(mine.locator(".receipt")).toHaveText("Waiting");
  await mine.click({ button: "right" });
  const menu = page.locator(".menu-layer");
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  const gap = async () => (await menu.boundingBox())!.y - (await mine.boundingBox())!.y;
  const before = await gap();
  const rowWas = (await mine.boundingBox())!.y;
  // The reply moves the chat up under the open menu.
  await expect(page.locator(".message--agent", { hasText: "second point" })).toBeVisible();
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
