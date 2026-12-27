// The apps plugin's pages where an app's page runs in its frame (docs/dev/plans/marketplace.md):
// an instance opened with `page_view`, its page with its chat beside it (a sheet under it on a
// phone), sending from the page into that chat, live state, card previews, and Preview, which
// neither sends nor saves. The Apps page, an app's page, and sources: src/ui/apps.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, online, settled, test } from "./helpers";

/** Opens the app on fresh fixtures. */
async function open(page: Page, route: string, prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }]));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`vendetta.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

const apps = (page: Page) => page.getByRole("main", { name: "Apps" });
const gymLog = (page: Page) => page.getByRole("main", { name: "Gym log" });
/** The gym log in use by the Training coach's chat, in the viewer. */
const inUse = (page: Page) => page.getByRole("main", { name: "Gym log" });

/** The mock's watches and unwatches of the gym log in use; the chat beside it follows its own pages too. */
const watchesOf = async () => ((await (await fetch(`${MOCK}/page-watches`)).json()) as { action: string; page: string }[]).filter((w) => w.page === "gym-log-3f9a1c").map((w) => w.action);

/** With `APPS_SHOTS=DIR`, keeps a picture for review, in the light and the dark. */
async function shot(page: Page, name: string) {
  const dir = process.env.APPS_SHOTS;
  if (!dir) return;
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await settled(page);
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
      await expect(page.locator('[data-link="online"]')).toHaveCount(0);
      const session = { version: 1, session: "2026-01-07-legs", title: "Legs", date: "2026-01-07", exercises: [{ id: "lunge", name: "Walking lunge", sets: 2, reps: "10", kg: 20, target: 10, rest: 90 }], log: {} };
      expect((await fetch(`${MOCK}/page-state?page=gym-log-3f9a1c`, { method: "POST", body: JSON.stringify(session) })).ok).toBe(true);
      await expect(frame.getByRole("heading", { name: "Back squat" })).toBeVisible();
      // Back again: the viewer follows the page again and passes on what changed.
      await fetch(`${MOCK}/link?clear`);
      await online(page);
      await expect.poll(async () => (await watchesOf()).length).toBeGreaterThan(before);
      await expect(frame.getByRole("heading", { name: "Legs", level: 1 })).toBeVisible();
      await expect(frame.getByRole("heading", { name: "Walking lunge" })).toBeVisible();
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
      // A page's own script may bring something of its into view or take the focus, as Review does when
      // it draws: here, below the screen, neither moves the gallery nor leaves what the owner was at.
      const review = vendetta.locator(".ui-row--card", { hasText: "Judge pictures or text variants" });
      const item = review.frameLocator("iframe.page-preview__frame").getByRole("tab").first();
      await review.scrollIntoViewIfNeeded();
      await expect(item).toBeAttached();
      const at = await review.evaluate((card) => {
        const list = card.closest(".ui-scroll")!;
        list.scrollTop += card.getBoundingClientRect().top - list.getBoundingClientRect().bottom - 50;
        return list.scrollTop;
      });
      // sleep-ok: what moved right before a page speaks counts as the page's
      await page.waitForTimeout(300);
      await item.evaluate((tab: HTMLElement) => {
        tab.scrollIntoView({ block: "nearest" });
        tab.focus();
        const dialog = document.body.appendChild(document.createElement("dialog"));
        dialog.innerHTML = "<button>OK</button>";
        dialog.showModal();
        const popover = document.body.appendChild(document.createElement("div"));
        popover.popover = "auto";
        popover.innerHTML = "<input autofocus>";
        popover.showPopover();
      });
      expect(await review.locator(".page-preview").evaluate((preview) => preview.scrollTop)).toBe(0);
      expect(await review.evaluate((card) => [card.closest(".ui-scroll")!.scrollTop, document.activeElement!.tagName])).toEqual([at, "BODY"]);
      // A reviewed source's app waiting for the owner keeps its icon alone, and says so.
      const added = market.locator(".ui-grid").nth(2);
      await expect(added.locator(".page-preview")).toHaveCount(0);
      await expect(added.locator(".ui-row__icon")).toHaveCount(2);
      await expect(added.getByText("Waiting for you")).toHaveCount(2);
      // Two across on a phone, more on a wide window.
      const boxes = await vendetta.locator(".ui-row--card").evaluateAll((cards) => cards.slice(0, 5).map((c) => c.getBoundingClientRect().top));
      const across = boxes.filter((top) => Math.abs(top - boxes[0]) < 2).length;
      expect(across).toBe(narrow ? 2 : 3);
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
