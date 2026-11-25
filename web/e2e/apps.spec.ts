// The apps plugin's pages against the mock's (docs/dev/plans/marketplace.md): the Apps
// page with its apps in use, marketplace tiles, source filter, and search; an app's page,
// whose Send to an agent puts its draft in a picked chat; an instance opened with
// `page_view`, its page with its chat beside it (a sheet under it on a phone), sending
// from the page into that chat; and Preview, which neither sends nor saves.
import { type Page, expect } from "@playwright/test";
import { MOCK, test } from "./helpers";

/** Opens the app on fresh fixtures; a phone hides the link's dot, so it is waited for attached. */
async function open(page: Page, route: string, prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`vendetta.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

const apps = (page: Page) => page.getByRole("main", { name: "Apps" });
const gymLog = (page: Page) => page.getByRole("main", { name: "Gym log" });
/** The gym log in use by the Training coach's chat, in the viewer. */
const inUse = (page: Page) => page.getByRole("main", { name: "Gym log" });
const DRAFT = 'Use the Vendetta app vendetta/gym-log ("Gym log") for this: run "vendetta apps use vendetta/gym-log" and follow its notes.';

/** The mock's watches and unwatches of the gym log in use; the chat beside it follows its own pages too. */
const watchesOf = async () => ((await (await fetch(`${MOCK}/page-watches`)).json()) as { action: string; page: string }[]).filter((w) => w.page === "gym-log-3f9a1c").map((w) => w.action);

/** With `APPS_SHOTS=DIR`, keeps a picture for review, in the light and the dark. */
async function shot(page: Page, name: string) {
  const dir = process.env.APPS_SHOTS;
  if (!dir) return;
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${dir}/${name}-${scheme}.png` });
  }
  await page.emulateMedia({ colorScheme: null });
}

for (const size of [
  { name: "wide", viewport: { width: 1440, height: 900 } },
  { name: "narrow", viewport: { width: 390, height: 844 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });
    const narrow = size.name === "narrow";

    async function openApps(page: Page) {
      await open(page, "#/p/apps/apps");
      await expect(apps(page).getByRole("heading", { name: "Apps", level: 1 })).toBeVisible();
    }

    test(`the Apps page lists apps in use, the marketplace, and sources, narrowed by source and search (${size.name})`, async ({ page }) => {
      await openApps(page);
      if (!narrow) await expect(page.locator(".sidebar .nav-item", { hasText: "Apps" })).toBeVisible();
      const inUse = apps(page).getByRole("region", { name: "In use" });
      const market = apps(page).getByRole("region", { name: "Marketplace" });
      await expect(inUse.locator(".ui-row--actions")).toHaveCount(2);
      // Newest use first: the app's name, under it the page's title, its agent and project; the age at the end.
      const first = inUse.locator(".ui-row--actions").first();
      await expect(first.locator(".ui-row__title")).toHaveText("Gym log");
      await expect(first.locator(".ui-row__text")).toHaveText("Training coach · peak-coach");
      await expect(inUse.locator(".ui-row--actions").nth(1).locator(".ui-row__text")).toHaveText("Release 0.9 · Release notes · vendetta");
      await expect(inUse.locator(".ui-row--actions").nth(1)).toContainText("Update available");
      await expect(market.locator(".ui-grid > .ui-row")).toHaveCount(18);
      // By source: Yours, then Vendetta, then ana.
      await expect(market.locator(".ui-text.is-kicker")).toHaveText(["Yours", "Vendetta", "ana"]);
      const yours = market.locator(".ui-grid").first();
      await expect(yours.locator(".ui-row")).toHaveCount(2);
      await expect(yours.locator(".ui-row").first()).toContainText("Cool-down stretches");
      await expect(market.locator(".ui-grid").nth(1).locator(".ui-row")).toHaveCount(14);
      // A card draws its icon (on a phone its preview alone) and its summary under its name.
      const tile = market.locator(".ui-row", { hasText: "Gym log" });
      if (narrow) await expect(tile.locator(".ui-row__icon")).toBeHidden();
      else await expect(tile.locator(".ui-row__icon svg")).toBeVisible();
      await expect(tile.locator(".ui-row__text")).toHaveText("Log a session set by set; rest timers and the session sent to your trainer.");
      await expect(apps(page).getByRole("region", { name: "Sources", exact: true })).toContainText("The index did not load: 404 Not Found");
      await shot(page, `apps-${size.name}`);

      if (narrow) {
        await apps(page).getByRole("button", { name: "Filter", exact: true }).click();
        await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "ana", exact: true }).click();
        await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Close", exact: true }).click();
      } else {
        await apps(page).getByRole("toolbar", { name: "Filters" }).getByRole("button", { name: "ana", exact: true }).click();
      }
      await expect(market.locator(".ui-grid > .ui-row")).toHaveCount(2);
      await expect(market.locator(".ui-text.is-kicker")).toHaveText(["ana"]);
      await apps(page).getByRole("searchbox", { name: "Search apps" }).fill("cards");
      await expect(market.locator(".ui-grid > .ui-row")).toHaveCount(1);
      await expect(market).toContainText("Language cards");
    });

    test(`an app's page sends its draft to a picked agent (${size.name})`, async ({ page }) => {
      await openApps(page);
      await apps(page).getByRole("region", { name: "Marketplace" }).locator(".ui-row", { hasText: "Gym log" }).click();
      await expect(gymLog(page).getByRole("heading", { name: "Gym log", level: 1 })).toBeVisible();
      await expect(gymLog(page)).toContainText("vendetta/gym-log");
      await expect(gymLog(page)).toContainText(/Version \d+\.\d+\.\d+/);
      // What it does is the summary; the agent's notes and the files wait, closed.
      await expect(gymLog(page).getByRole("region", { name: "What it does" })).toContainText("Log a session set by set");
      const notes = gymLog(page).getByRole("region", { name: "Notes for the agent" });
      const files = gymLog(page).getByRole("region", { name: "Files" });
      await expect(notes.getByRole("button", { name: "Notes for the agent" })).toHaveAttribute("aria-expanded", "false");
      await expect(files).not.toContainText("app.js");
      await shot(page, `app-${size.name}`);
      await files.getByRole("button", { name: "Files" }).click();
      await expect(files).toContainText(/app\.js\d+\.\d KiB/);
      await notes.getByRole("button", { name: "Notes for the agent" }).click();
      await expect(notes).toContainText("The state");
      await gymLog(page).getByRole("button", { name: "Send to an agent" }).click();
      const dialog = page.getByRole("dialog", { name: "Send to agent" });
      await dialog.getByRole("textbox", { name: "Find a chat" }).fill("parity");
      await dialog.getByRole("list", { name: "Live chats" }).getByRole("listitem").click();
      await expect(dialog).toHaveCount(0);
      await expect(page).toHaveURL(/#\/topic\/t1$/);
      await expect(page.getByRole("textbox", { name: "Message" })).toContainText(DRAFT);
    });

    test(`an app in use opens beside its chat, and what its page sends reaches that chat (${size.name})`, async ({ page }) => {
      await openApps(page);
      await apps(page).getByRole("region", { name: "In use" }).locator(".ui-row__main", { hasText: "Training coach" }).click();
      // Never sent in its chat, the page opens with the chat messaging names from the row.
      await expect(page).toHaveURL(/#\/view\/gym-log-3f9a1c\/t7$/);
      await expect(inUse(page).getByRole("heading", { name: "Gym log", level: 1 })).toBeVisible();
      const frame = inUse(page).frameLocator(".page-view__frame iframe");
      // The page draws the session its state holds, with the sets already ticked.
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      await expect(frame.locator("#count")).toHaveText("2/11 sets");
      const chat = inUse(page).getByRole("complementary", { name: "Chat" });
      if (narrow) {
        // Under the page, the agent and its newest line; a tap opens the chat as a sheet.
        await expect(chat).toHaveCount(0);
        await expect(inUse(page).getByRole("button", { name: "Chat with Training coach" })).toBeVisible();
      } else {
        await expect(chat.getByRole("heading", { name: "Training coach" })).toBeVisible();
      }
      // An app's instance is one already: no Save as app.
      await expect(inUse(page).getByRole("button", { name: "Save as app" })).toHaveCount(0);
      await shot(page, `instance-${size.name}`);
      await frame.getByRole("button", { name: "Set 3 done" }).first().click();
      await frame.getByRole("button", { name: "Send 2 sets to trainer" }).click();
      await expect(frame.locator("#toast")).toHaveText("Sent");
      if (narrow) {
        const peek = inUse(page).getByRole("button", { name: "Chat with Training coach" });
        await expect(peek).toContainText("Full body");
        await peek.click();
      }
      const sent = chat.locator(".message--owner", { hasText: "Squat: 60x8, 60x8" });
      await expect(sent.locator(".from-page")).toHaveText("from Gym log");
      await expect(sent).toContainText("Full body · 2026-01-05 · 3/11 sets");
      if (narrow) await shot(page, `instance-sheet-${size.name}`);
      await chat.getByRole("button", { name: "Open chat" }).click();
      await expect(page).toHaveURL(/#\/topic\/t7$/);
    });

    test(`one of your own apps shows the chat that added it, and Remove takes it out (${size.name})`, async ({ page }) => {
      await openApps(page);
      await apps(page).getByRole("region", { name: "Marketplace" }).locator(".ui-row", { hasText: "Cool-down stretches" }).click();
      const mine = page.getByRole("main", { name: "Cool-down stretches" });
      await expect(mine).toContainText("local/stretches");
      await expect(mine).toContainText("Yours");
      await expect(mine.locator(".ui-row", { hasText: "Added by" })).toContainText("Training coach");
      await shot(page, `app-yours-${size.name}`);
      await mine.getByRole("button", { name: "Remove" }).click();
      const confirm = page.getByRole("dialog").filter({ hasText: "Remove Cool-down stretches from your apps?" });
      await confirm.getByRole("button", { name: "Remove" }).click();
      await expect(apps(page).getByRole("region", { name: "Marketplace" }).locator(".ui-grid").first().locator(".ui-row")).toHaveCount(1);
    });

    test(`a page an agent sent offers Save as app, which drafts the ask in its chat (${size.name})`, async ({ page }) => {
      await open(page, "#/view/2026-10-31-training-log");
      const view = page.getByRole("main", { name: "Training log" });
      await view.getByRole("button", { name: "Save as app" }).click();
      const draft = 'Save the page "Training log" (2026-10-31-training-log) as an app in my marketplace: run "vendetta apps add --from-page 2026-10-31-training-log", fill its agent notes, and check it.';
      const chat = view.getByRole("complementary", { name: "Chat" });
      await expect(chat.getByRole("textbox", { name: "Message" })).toContainText(draft);
      if (!narrow) await shot(page, `save-as-app-${size.name}`);
      // Nothing was sent.
      await expect(chat.locator(".message--owner", { hasText: "Save the page" })).toHaveCount(0);
    });

    test(`an open gym log switches to the new session the agent writes, and stops hearing once closed (${size.name})`, async ({ page }) => {
      // As a reload of the viewer opened from In use leaves it: the page and its chat.
      await open(page, "#/view/gym-log-3f9a1c/t7");
      const frame = inUse(page).frameLocator(".page-view__frame iframe");
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      // Opened from its address, the viewer reads the Apps page: an instance gets no Save as app.
      await expect.poll(async () => (await (await fetch(`${MOCK}/ui-opened`)).json()) as string[]).toContain("apps/apps");
      await expect(inUse(page).getByRole("button", { name: "Download page" })).toBeVisible();
      await expect(inUse(page).getByRole("button", { name: "Save as app" })).toHaveCount(0);
      // The newest says it is followed (a reload or a remount may have come before).
      await expect.poll(async () => (await watchesOf()).at(-1)).toBe("watch");
      // The trainer writes tomorrow's session into the state file.
      const session = {
        version: 1,
        session: "2026-01-06-upper",
        title: "Upper body",
        date: "2026-01-06",
        exercises: [{ id: "press", name: "Overhead press", sets: 3, reps: "6–8", kg: 35, target: 8, rest: 120 }],
        log: {},
      };
      const written = await fetch(`${MOCK}/page-state?page=gym-log-3f9a1c`, { method: "POST", body: JSON.stringify(session) });
      expect(written.ok).toBe(true);
      await expect(frame.getByRole("heading", { name: "Upper body", level: 1 })).toBeVisible();
      await expect(frame.getByRole("heading", { name: "Overhead press" })).toBeVisible();
      await expect(frame.locator("#count")).toHaveText("0/3 sets");
      await expect(frame.locator("#toast")).toHaveText("A new one arrived from your agent");
      if (!narrow) await shot(page, `live-${size.name}`);
      await page.goto("/#/p/apps/apps");
      await expect.poll(async () => (await watchesOf()).at(-1)).toBe("unwatch");
    });

    test(`a gym log open while the link is down shows the session written meanwhile once it is back (${size.name})`, async ({ page }) => {
      await open(page, "#/view/gym-log-3f9a1c");
      const frame = inUse(page).frameLocator(".page-view__frame iframe");
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      await expect.poll(async () => (await watchesOf()).at(-1)).toBe("watch");
      const before = (await watchesOf()).length;
      // The link drops and stays down while the trainer writes a new session: no page_state reaches anyone.
      await fetch(`${MOCK}/link?refuse`);
      await fetch(`${MOCK}/link?drop`);
      await expect(page.locator(".link-dot.link-online")).toHaveCount(0);
      const session = { version: 1, session: "2026-01-07-legs", title: "Legs", date: "2026-01-07", exercises: [{ id: "lunge", name: "Walking lunge", sets: 2, reps: "10", kg: 20, target: 10, rest: 90 }], log: {} };
      expect((await fetch(`${MOCK}/page-state?page=gym-log-3f9a1c`, { method: "POST", body: JSON.stringify(session) })).ok).toBe(true);
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      // Back again: the viewer follows the page again and passes on what changed.
      await fetch(`${MOCK}/link?clear`);
      await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 30_000 });
      await expect.poll(async () => (await watchesOf()).length).toBeGreaterThan(before);
      await expect(frame.getByRole("heading", { name: "Legs", level: 1 })).toBeVisible();
      await expect(frame.getByRole("heading", { name: "Walking lunge" })).toBeVisible();
    });

    test(`Add source asks for a name, an index URL, and whether to review each app, and sends them (${size.name})`, async ({ page }) => {
      await openApps(page);
      await apps(page).getByRole("button", { name: "Add source" }).click();
      const dialog = page.getByRole("dialog", { name: "Add a source" });
      await expect(dialog).toContainText("Agents will follow the notes of this source's apps.");
      await dialog.getByRole("textbox", { name: "Name" }).fill("lee");
      await dialog.getByRole("textbox", { name: "Index URL" }).fill("https://lee.example/apps/index.json");
      const review = dialog.getByRole("switch", { name: "Review each app before agents use it" });
      await expect(review).toHaveAttribute("aria-checked", "false");
      await review.click();
      await expect(review).toHaveAttribute("aria-checked", "true");
      if (!narrow) await shot(page, `add-source-${size.name}`);
      await dialog.getByRole("button", { name: "Add" }).click();
      await expect(dialog).toHaveCount(0);
      await expect(apps(page).getByRole("region", { name: "Sources", exact: true })).toContainText("https://lee.example/apps/index.json");
      const actions = (await (await fetch(`${MOCK}/ui-actions`)).json()) as { plugin: string; node: string; context?: unknown }[];
      expect(actions.filter((a) => a.plugin === "apps")).toEqual([{ plugin: "apps", page: "apps", node: "add-source", choice: 0, context: { fields: { name: "lee", url: "https://lee.example/apps/index.json", review: "true" } } }]);
      await expect(apps(page).getByRole("region", { name: "Sources", exact: true }).locator(".ui-row", { hasText: "lee" })).toContainText("Reviews each app");
    });

    test(`every app that runs shows itself on its card, a gallery two across on a phone (${size.name})`, async ({ page }) => {
      await openApps(page);
      const market = apps(page).getByRole("region", { name: "Marketplace" });
      const vendetta = market.locator(".ui-grid").nth(1);
      await expect(vendetta).toHaveClass(/ui-gallery/);
      await expect(vendetta.locator(".ui-row--card")).toHaveCount(14);
      // The gym log's card draws its own page, with its starting state, inert.
      const card = vendetta.locator(".ui-row--card", { hasText: "Gym log" });
      await card.scrollIntoViewIfNeeded();
      await expect(card.getByRole("img", { name: "Gym log preview" })).toBeVisible();
      const frame = card.frameLocator("iframe.page-preview__frame");
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      const shown = card.locator("iframe.page-preview__frame");
      await expect(shown).toHaveAttribute("tabindex", "-1");
      expect(await shown.evaluate((f) => getComputedStyle(f).pointerEvents)).toBe("none");
      // Zoomed, never transformed, so its text is drawn at the screen's resolution.
      expect(await shown.evaluate((f) => [getComputedStyle(f).transform, Number(getComputedStyle(f).zoom) < 1])).toEqual(["none", true]);
      // Meal log shows its preview state, a day half eaten, not the empty start.
      const meals = vendetta.locator(".ui-row--card", { hasText: "Meal log" });
      await meals.scrollIntoViewIfNeeded();
      await expect(meals.frameLocator("iframe.page-preview__frame").getByText("1190", { exact: true }).first()).toBeVisible();
      // A reviewed source's app waiting for the owner keeps its icon alone, and says so.
      const added = market.locator(".ui-grid").nth(2);
      await expect(added.locator(".page-preview")).toHaveCount(0);
      await expect(added.locator(".ui-row__icon")).toHaveCount(2);
      await expect(added.getByText("Waiting for you")).toHaveCount(2);
      // Two across on a phone, more on a wide window.
      const boxes = await vendetta.locator(".ui-row--card").evaluateAll((cards) => cards.slice(0, 5).map((c) => c.getBoundingClientRect().top));
      const across = boxes.filter((top) => Math.abs(top - boxes[0]) < 2).length;
      expect(across).toBe(narrow ? 2 : 4);
      // Pressing the card, preview and all, opens the app's page.
      await card.locator(".page-preview").click();
      await expect(page).toHaveURL(/#\/p\/apps\/app-vendetta_gym-log$/);
    });

    test(`an app's page shows the app phone-shaped beside what it does, above it on a phone (${size.name})`, async ({ page }) => {
      await open(page, "#/p/apps/app-vendetta_gym-log");
      const shot = gymLog(page).getByRole("img", { name: "Gym log preview" });
      await expect(shot).toBeVisible();
      await expect(shot.frameLocator("iframe").getByRole("heading", { name: "Back squat" })).toBeVisible();
      const about = gymLog(page).getByText("What it does");
      const [s, a] = [await shot.boundingBox(), await about.boundingBox()];
      if (narrow) expect(s!.y + s!.height).toBeLessThanOrEqual(a!.y);
      else expect(s!.x + s!.width).toBeLessThanOrEqual(a!.x);
      // Phone-shaped: taller than wide.
      expect(s!.height / s!.width).toBeGreaterThan(2);
      // A reviewed source's app waiting for the owner is drawn once its page opens, from its fetched files,
      // with Allow.
      await open(page, "#/p/apps/app-ana_climbing-log");
      await expect(page.getByRole("img", { name: "Climbing log preview" })).toBeVisible();
      await expect(page.getByRole("img", { name: "Climbing log preview" }).frameLocator("iframe").getByRole("heading", { name: "Climbing log" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Allow", exact: true })).toBeVisible();
      await expect(page.getByText("Waiting for you").first()).toBeVisible();
    });

    test(`Preview runs an app's page with sending and saving off (${size.name})`, async ({ page }) => {
      await open(page, "#/p/apps/app-vendetta_gym-log");
      await gymLog(page).getByRole("button", { name: "Preview" }).click();
      await expect(page).toHaveURL(/#\/preview\/preview-vendetta-gym-log$/);
      const view = page.getByRole("main", { name: "Gym log" });
      await expect(view.getByText("Preview: what you do here is not sent or saved")).toBeVisible();
      await expect(view.getByRole("complementary", { name: "Chat" })).toHaveCount(0);
      await expect(view.getByRole("button", { name: /^Chat with/ })).toHaveCount(0);
      const frame = view.frameLocator(".page-view__frame iframe");
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      await frame.getByRole("button", { name: "Set 1 done" }).first().click();
      await expect(frame.locator("#toast")).toHaveText("Not saved");
      await frame.getByRole("button", { name: "Send 1 set to trainer" }).click();
      await expect(frame.locator("#toast")).toHaveText("Not sent: This is a preview: sending is off");
    });
  });
}

test("a page_view of a page the folder no longer has says so", async ({ page }) => {
  await open(page, "#/view/gone-page");
  await expect(page.getByRole("alert").filter({ hasText: "No page has that name" })).toBeVisible();
});

test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  test("a phone's dock keeps what fits beside New agent, and the list's ⋯ menu holds the plugins' screens past it", async ({ page }) => {
    await open(page, "#/");
    const dock = page.getByRole("navigation", { name: "Screens" });
    await expect.poll(() => dock.getByRole("button").evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")))).toEqual(["Chats", "Overview", "Apps", "Tasks", "Schedules", "Settings"]);
    await expect(page.getByRole("button", { name: "New agent" }).last()).toBeInViewport({ ratio: 1 });
    if (process.env.APPS_SHOTS) await page.screenshot({ path: `${process.env.APPS_SHOTS}/dock-now-390.png` });
    await page.getByRole("button", { name: "More", exact: true }).tap();
    await expect(page.getByRole("menuitem", { name: "Changes" })).toBeVisible();
    await page.getByRole("menuitem", { name: "Issues" }).tap();
    await expect(page).toHaveURL(/#\/p\/forges\/forges$/);
  });
});
