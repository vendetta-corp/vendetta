// The overview's dashboard against the mock: lanes and their counts, cards moving between lanes,
// questions and approvals answered on their cards, filters and search, the keyboard, the bottom
// strip, ended conversations, and a phone's pages.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, sentFrames, online, test } from "./helpers";

const SHOTS = process.env.SHOTS;

const dash = (page: Page) => page.getByRole("main", { name: "Overview" });
const lane = (page: Page, name: string) => dash(page).getByRole("region", { name, exact: true });
const card = (page: Page, title: string) => dash(page).getByRole("group", { name: title, exact: true });
const count = (page: Page, name: string) => lane(page, name).locator(".dash-lane__head .dash-count__in");

/** Waits for every animation that ends to have ended: cards, ghosts, counts. Running glyphs breathe forever and are left out. */
async function settled(page: Page) {
  await expect
    .poll(() => page.evaluate(() => document.getAnimations().filter((a) => a.playState === "running" && a.effect?.getTiming().iterations !== Infinity).length), { intervals: [100] })
    .toBe(0);
  await expect(page.locator(".dash-ghosts > *")).toHaveCount(0);
  // A phone's pager has stopped where its swipe or tab sent it.
  await expect.poll(() => page.evaluate(() => document.querySelector(".dash-pager")?.scrollLeft ?? 0), { intervals: [150] }).toBe(await page.evaluate(() => {
    const pager = document.querySelector(".dash-pager");
    return pager ? Math.round(pager.scrollLeft / pager.clientWidth) * pager.clientWidth : 0;
  }));
}

/** A phone's overview, opened from the chat list. */
async function openOverview(page: Page) {
  await open(page, "#/");
  await page.getByRole("button", { name: "Overview" }).click();
  await expect(page).toHaveURL(/#\/p\/dashboard\/overview$/);
}

/** Counts the cards that travelled or faded over the page from now on. */
async function watchGhosts(page: Page) {
  await page.evaluate(() => {
    const seen = { ghosts: 0, moves: 0 };
    (window as unknown as { motion: typeof seen }).motion = seen;
    new MutationObserver((records) => {
      for (const r of records) seen.ghosts += r.addedNodes.length;
    }).observe(document.querySelector(".dash-ghosts")!, { childList: true });
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args: Parameters<typeof animate>) {
      if ((this as HTMLElement).dataset?.card !== undefined || (this as HTMLElement).classList?.contains("is-ghost")) seen.moves++;
      return animate.apply(this, args);
    };
  });
}
const motion = (page: Page) => page.evaluate(() => (window as unknown as { motion: { ghosts: number; moves: number } }).motion);

test.describe("desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("shows every agent in its lane with counts, its project, provider, todo, team, and schedule", async ({ page }) => {
    await open(page, "#/");
    await expect(dash(page).getByRole("heading", { name: "Overview" })).toBeVisible();
    await expect(dash(page).locator(".dash-verdict")).toHaveText(/^2 agents need you · \d+ working$/);
    await expect(lane(page, "Needs you").getByRole("group")).toHaveCount(2);
    await expect(count(page, "Needs you")).toHaveText("2");
    await expect(card(page, "Fix the HUD resize")).toBeVisible();
    await expect(lane(page, "Needs you").getByRole("group", { name: "Release notes" })).toBeVisible();
    await expect(lane(page, "Working").getByRole("group", { name: "Web client parity" })).toBeVisible();
    await expect(lane(page, "Ready").getByRole("group", { name: "Checkout copy" })).toBeVisible();
    await expect(lane(page, "Ended today").getByRole("group", { name: "Personal coach" })).toBeVisible();
    await expect(count(page, "Working")).toHaveText(String(await lane(page, "Working").getByRole("group").count()));

    // A question says so in its tone; an approval shows its call in mono.
    await expect(card(page, "Fix the HUD resize").locator(".dash-card__kicker")).toHaveText("Question");
    await expect(card(page, "Release notes").locator(".dash-card__kicker")).toHaveText("Approval");
    await expect(card(page, "Release notes").locator("code")).toHaveText("Run git push origin main");
    // A tool call in flight in mono; a ready agent's last reply.
    await expect(card(page, "Web client parity").locator(".dash-card__line.is-mono")).toHaveText("Bash(bun run e2e --grep 'working line')");
    await expect(card(page, "Checkout copy").locator(".dash-card__line")).not.toBeEmpty();

    // The meta line: project, provider, todo progress, team, and the schedule that started it.
    const parity = card(page, "Web client parity");
    await expect(parity.locator(".dash-meta").first()).toHaveText("vendetta");
    await expect(parity.getByRole("img", { name: "Claude" })).toBeVisible();
    await expect(parity.locator(".dash-todo")).toHaveText("2/5");
    await expect(parity.locator(".dash-team")).toHaveText("↳ Fix the HUD resize");
    await expect(card(page, "Fix the HUD resize").locator(".dash-team")).toHaveText("Manages 2");
    await expect(card(page, "Resumed audit").locator(".dash-schedule")).toHaveText("⏱ daily-health-check");
    // The project's colour square is coloured.
    await expect(parity.locator(".dash-square.has-pc")).toHaveCount(1);
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-desktop.png` });
    }

    // The todo bar grows as the list moves on.
    const width = () => parity.locator(".dash-todo__fill").evaluate((el) => el.getBoundingClientRect().width);
    const before = await width();
    await fetch(`${MOCK}/todo?topic=t1&done=4&total=5`);
    await expect(parity.locator(".dash-todo")).toHaveText("4/5");
    await expect.poll(width).toBeGreaterThan(before * 1.9);
  });

  test("moves a card to its new lane when the agent changes state, animated", async ({ page }) => {
    await open(page, "#/");
    await expect(lane(page, "Ready").getByRole("group", { name: "Checkout copy" })).toBeVisible();
    const working = Number(await count(page, "Working").textContent());
    await watchGhosts(page);
    await fetch(`${MOCK}/state?topic=t4&state=running`);
    await expect(lane(page, "Working").getByRole("group", { name: "Checkout copy" })).toBeVisible();
    await expect(lane(page, "Ready").getByRole("group", { name: "Checkout copy" })).toHaveCount(0);
    await expect(count(page, "Working")).toHaveText(String(working + 1));
    // It travelled over the page, and the cards around it moved.
    expect((await motion(page)).ghosts).toBeGreaterThan(0);
    expect((await motion(page)).moves).toBeGreaterThan(1);
    // Once landed, no ghost is left and the card shows where it is.
    await expect(dash(page).locator(".dash-ghosts > *")).toHaveCount(0);
    await expect(lane(page, "Working").getByRole("group", { name: "Checkout copy" })).toBeVisible();
    // An agent that exits leaves for Ended today.
    await fetch(`${MOCK}/exit?topic=t4`);
    await expect(lane(page, "Ended today").getByRole("group", { name: "Checkout copy" })).toBeVisible();
  });

  test("answers a question on its card through its button, and the card leaves Needs you", async ({ page }) => {
    const presses = sentFrames(page, ["press"]);
    await open(page, "#/");
    const hud = card(page, "Fix the HUD resize");
    // The recommended option first and filled.
    const answers = hud.locator(".dash-answer");
    await expect(answers).toHaveText(["Top right", "Bottom right", "Follow the focused pane"]);
    await expect(answers.first()).toHaveClass(/btn--primary/);
    await answers.filter({ hasText: "Bottom right" }).click();
    await expect.poll(() => presses.length).toBe(1);
    expect(presses[0]).toMatchObject({ type: "press", topic: "t2" });
    await expect(lane(page, "Needs you").getByRole("group", { name: "Fix the HUD resize" })).toHaveCount(0);
    await expect(count(page, "Needs you")).toHaveText("1");
    // The agent goes on working, then is ready.
    await expect(lane(page, "Working").getByRole("group", { name: "Fix the HUD resize" }).or(lane(page, "Ready").getByRole("group", { name: "Fix the HUD resize" }))).toBeVisible();
  });

  test("approves and denies on the card, by button and by key", async ({ page }) => {
    const presses = sentFrames(page, ["press"]);
    await open(page, "#/");
    const notes = card(page, "Release notes");
    await expect(notes.locator(".dash-answer")).toHaveText(["Approve", "Deny"]);
    await notes.locator(".dash-answer", { hasText: "Approve" }).click();
    await expect.poll(() => presses.map((p) => p.data)).toEqual(["a:t3dialog:allow"]);
    await expect(lane(page, "Needs you").getByRole("group", { name: "Release notes" })).toHaveCount(0);

    // Deny, from the keyboard on the focused card.
    await open(page, "#/");
    await card(page, "Release notes").focus();
    await expect(card(page, "Release notes")).toHaveClass(/is-focused/);
    await page.keyboard.press("d");
    await expect.poll(() => presses.map((p) => p.data)).toEqual(["a:t3dialog:allow", "a:t3dialog:deny"]);
    await expect(lane(page, "Needs you").getByRole("group", { name: "Release notes" })).toHaveCount(0);
  });

  test("filters by project and provider, and searches", async ({ page }) => {
    await open(page, "#/");
    const filters = dash(page).getByRole("toolbar", { name: "Filters" });
    await expect(filters.getByRole("button", { name: "All projects" })).toHaveAttribute("aria-pressed", "true");
    await filters.getByRole("button", { name: "acme-art.shop" }).click();
    await expect(filters.getByRole("button", { name: "All projects" })).toHaveAttribute("aria-pressed", "false");
    await expect(card(page, "Checkout copy")).toBeVisible();
    await expect(card(page, "Web client parity")).toHaveCount(0);
    await expect(count(page, "Needs you")).toHaveText("0");
    await expect(lane(page, "Needs you")).toContainText("Nothing waiting");
    await filters.getByRole("button", { name: "All projects" }).click();
    await expect(card(page, "Web client parity")).toBeVisible();

    await filters.getByRole("button", { name: "Any provider" }).click();
    await page.getByRole("menuitemradio", { name: "OpenCode" }).click();
    await expect(card(page, "Product photos")).toBeVisible();
    await expect(card(page, "Checkout copy")).toHaveCount(0);
    await filters.getByRole("button", { name: "OpenCode" }).click();
    await page.getByRole("menuitemradio", { name: "Any provider" }).click();
    await expect(card(page, "Checkout copy")).toBeVisible();

    // `/` searches; Esc clears it.
    await page.keyboard.press("/");
    await expect(dash(page).getByRole("searchbox", { name: "Search agents" })).toBeFocused();
    await page.keyboard.type("photos");
    await expect(card(page, "Product photos")).toBeVisible();
    await expect(card(page, "Checkout copy")).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(dash(page).getByRole("searchbox", { name: "Search agents" })).toHaveValue("");
    await expect(card(page, "Checkout copy")).toBeVisible();
  });

  test("steps through lanes and cards with the keyboard, opens, and answers", async ({ page }) => {
    const presses = sentFrames(page, ["press"]);
    await open(page, "#/");
    await expect(card(page, "Fix the HUD resize")).toBeVisible();
    await page.keyboard.press("ArrowDown");
    const first = lane(page, "Needs you").getByRole("group").first();
    await expect(first).toHaveClass(/is-focused/);
    await expect(first).toBeFocused();
    await page.keyboard.press("ArrowRight");
    await expect(lane(page, "Working").getByRole("group").first()).toHaveClass(/is-focused/);
    await page.keyboard.press("ArrowDown");
    await expect(lane(page, "Working").getByRole("group").nth(1)).toHaveClass(/is-focused/);
    await page.keyboard.press("ArrowLeft");
    await expect(lane(page, "Needs you").getByRole("group").nth(1)).toHaveClass(/is-focused/);
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-desktop-focus.png` });
    }
    // The question's first option by its number.
    await card(page, "Fix the HUD resize").focus();
    await page.keyboard.press("1");
    await expect.poll(() => presses.length).toBe(1);
    // Enter opens the focused card's chat.
    await card(page, "Checkout copy").focus();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/#\/topic\/t4$/);
  });

  test("the bottom strip shows the next runs and today's tasks, and opens them", async ({ page }) => {
    await open(page, "#/");
    const strip = dash(page).getByRole("region", { name: "Coming up" });
    await expect(strip.getByRole("button", { name: "Next runs" })).toContainText("daily-health-check");
    await expect(strip.getByRole("button", { name: "Today's tasks" })).toContainText("overdue");
    await strip.getByRole("button", { name: "Next runs" }).click();
    await expect(page).toHaveURL(/#\/schedules$/);
    await page.goBack();
    await dash(page).getByRole("region", { name: "Coming up" }).getByRole("button", { name: "Today's tasks" }).click();
    await expect(page).toHaveURL(/#\/tasks$/);
  });

  test("an ended conversation's menu resumes it; a live card's hover offers open, terminal, and stop", async ({ page }) => {
    const agents = sentFrames(page, ["agents"]);
    await open(page, "#/");
    const coach = card(page, "Personal coach");
    await coach.getByRole("button", { name: "Actions for Personal coach" }).click();
    await page.getByRole("menuitem", { name: "Resume" }).click();
    await page.getByRole("dialog").getByRole("button", { name: /^Resume/ }).click();
    await expect.poll(() => agents.some((f) => f.action === "resume")).toBe(true);
    await expect(coach.locator(".state-dot.is-starting")).toBeVisible();

    const parity = card(page, "Web client parity");
    await parity.hover();
    await expect(parity.getByRole("button", { name: "Terminal of Web client parity" })).toBeVisible();
    await parity.getByRole("button", { name: "Stop Web client parity" }).click();
    await expect(page.getByRole("dialog", { name: "Stop Web client parity?" })).toBeVisible();
    await page.keyboard.press("Escape");
    await parity.getByRole("button", { name: "Open Web client parity" }).click();
    await expect(page).toHaveURL(/#\/topic\/t1$/);
  });

  test("schedule problems and project files waiting show as notices", async ({ page }) => {
    await open(page, "#/");
    const notices = dash(page).getByRole("list", { name: "Notices" });
    await expect(notices).toContainText("Needs recovery");
    await expect(notices).toContainText("vendetta.toml waits for you to trust its folder");
  });

  test("a worker an install left on its old build asks for a restart, first among the notices", async ({ page }) => {
    await open(page, "#/");
    const notices = dash(page).getByRole("list", { name: "Notices" });
    await expect(notices).toContainText("Needs recovery");
    // It comes after the page was drawn, as the dashboard publishes it again.
    await fetch(`${MOCK}/ui?replaced=1`);
    await expect(notices.getByRole("listitem").first()).toContainText("Restart the worker");
    await expect(notices).toContainText("It still runs the old build");
    await fetch(`${MOCK}/ui?replaced=0`);
    await expect(notices).not.toContainText("Restart the worker");
  });

  test("filters by team, a sub-team's members too, with a project; chips remove each; kept across a reload", async ({ page }) => {
    await open(page, "#/");
    const filters = dash(page).getByRole("toolbar", { name: "Filters" });
    const active = dash(page).getByRole("group", { name: "Active filters" });
    await expect(active).toHaveCount(0);
    // Cards the filter takes away fade under the lanes, never over the cards moving into their place.
    await page.evaluate(() => {
      const seen = { over: 0, under: 0 };
      (window as unknown as { leaving: typeof seen }).leaving = seen;
      new MutationObserver((r) => (seen.under += r.reduce((n, x) => n + x.addedNodes.length, 0))).observe(document.querySelector(".dash-ghosts.is-under")!, { childList: true });
      new MutationObserver((r) => (seen.over += r.reduce((n, x) => n + x.addedNodes.length, 0))).observe(document.querySelector(".dash-ghosts:not(.is-under)")!, { childList: true });
    });
    await filters.getByRole("button", { name: "Any team" }).click();
    await page.getByRole("menuitemradio", { name: "Docs lead" }).click();
    await expect.poll(() => page.evaluate(() => (window as unknown as { leaving: { under: number } }).leaving.under)).toBeGreaterThan(0);
    const under = await page.evaluate(() => getComputedStyle(document.querySelector(".dash-ghosts.is-under")!).zIndex);
    const lanes = await page.evaluate(() => getComputedStyle(document.querySelector(".dash-lanes")!).zIndex);
    expect(Number(under)).toBeLessThan(Number(lanes));
    // Docs lead, its members, and its sub-manager's members, in any project.
    for (const title of ["Docs lead", "Changelog sweep", "API reference lead", "Endpoint examples", "Error codes table"]) await expect(card(page, title)).toBeVisible();
    await expect(card(page, "Checkout copy")).toHaveCount(0);
    await expect(card(page, "Web client parity")).toHaveCount(0);
    // With a project: only the team's agents in it.
    await filters.getByRole("button", { name: "docs-site" }).click();
    await expect(card(page, "Endpoint examples")).toBeVisible();
    await expect(card(page, "Changelog sweep")).toHaveCount(0);
    await expect(active.getByText("Team: Docs lead")).toBeVisible();
    await expect(active.getByText("Project: docs-site")).toBeVisible();
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-desktop-team.png` });
    }
    // Kept on this device.
    await page.reload();
    await online(page);
    await expect(active.getByText("Team: Docs lead")).toBeVisible();
    await expect(card(page, "Endpoint examples")).toBeVisible();
    await expect(card(page, "Changelog sweep")).toHaveCount(0);
    // Each chip removes its filter; Clear removes them all.
    await active.getByRole("button", { name: "Remove Project: docs-site" }).click();
    await expect(card(page, "Changelog sweep")).toBeVisible();
    await expect(card(page, "Checkout copy")).toHaveCount(0);
    await page.keyboard.press("/");
    await page.keyboard.type("examples");
    await expect(active.getByText("Search: examples")).toBeVisible();
    await expect(card(page, "Docs lead")).toHaveCount(0);
    await active.getByRole("button", { name: "Clear" }).click();
    await expect(active).toHaveCount(0);
    await expect(card(page, "Checkout copy")).toBeVisible();
    await expect(dash(page).getByRole("searchbox", { name: "Search agents" })).toHaveValue("");
  });

  test("a manager's card shows its team", async ({ page }) => {
    await open(page, "#/");
    const lead = card(page, "API reference lead");
    await lead.hover();
    await lead.getByRole("button", { name: "Show the team of API reference lead" }).click();
    for (const title of ["API reference lead", "Endpoint examples", "Error codes table"]) await expect(card(page, title)).toBeVisible();
    await expect(card(page, "Docs lead")).toHaveCount(0);
    await expect(dash(page).getByRole("group", { name: "Active filters" }).getByText("Team: API reference lead")).toBeVisible();
    // Its menu offers it too; a member's does not.
    await card(page, "Endpoint examples").click({ button: "right" });
    await expect(page.getByRole("menuitem", { name: "Show team" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await lead.click({ button: "right" });
    await expect(page.getByRole("menuitem", { name: "Show team" })).toBeVisible();
  });
});

test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("lanes are pages under tabs with counts, opening on Needs you, with what comes up at its end", async ({ page }) => {
    await openOverview(page);
    const tabs = dash(page).getByRole("tablist", { name: "Lanes" });
    await expect(tabs.getByRole("tab")).toHaveText([/^Needs you\s*2$/, /^Working\s*\d+$/, /^Ready\s*\d+$/, "Ended"]);
    await expect(tabs.getByRole("tab", { name: /Needs you/ })).toHaveAttribute("aria-selected", "true");
    await expect(card(page, "Fix the HUD resize")).toBeInViewport();
    await expect(dash(page).getByRole("region", { name: "Coming up" })).toContainText("daily-health-check");
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-phone.png` });
    }

    // A tab scrolls to its page, and the underline follows.
    const line = () => dash(page).locator(".dash-tabs__line").evaluate((el) => el.getBoundingClientRect().left);
    const before = await line();
    await tabs.getByRole("tab", { name: /Working/ }).click();
    await expect(tabs.getByRole("tab", { name: /Working/ })).toHaveAttribute("aria-selected", "true");
    await expect(card(page, "Web client parity")).toBeInViewport();
    await expect.poll(line).toBeGreaterThan(before + 60);
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-phone-working.png` });
    }

    // The filter sheet narrows to a project.
    await dash(page).getByRole("button", { name: "Filter" }).click();
    await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "acme-art.shop" }).click();
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-phone-filter.png` });
    }
    await page.keyboard.press("Escape");
    await expect(card(page, "Web client parity")).toHaveCount(0);
    await tabs.getByRole("tab", { name: /Ready/ }).click();
    await expect(card(page, "Checkout copy")).toBeInViewport();
  });

  test("answers a question on its card and opens a card's chat", async ({ page }) => {
    await openOverview(page);
    await card(page, "Fix the HUD resize").locator(".dash-answer", { hasText: "Top right" }).click();
    await expect(dash(page).getByRole("tabpanel", { name: "Needs you" }).getByRole("group", { name: "Fix the HUD resize" })).toHaveCount(0);
    await card(page, "Release notes").locator(".dash-card__title").click();
    await expect(page).toHaveURL(/#\/topic\/t3$/);
  });

  test("the filter sheet picks a team, its chips remove filters, and a manager's menu shows its team", async ({ page }) => {
    await openOverview(page);
    await dash(page).getByRole("button", { name: "Filter" }).click();
    const sheet = page.getByRole("dialog", { name: "Filter" });
    await sheet.getByRole("button", { name: "Any team" }).click();
    await page.getByRole("menuitemradio", { name: "Docs lead" }).click();
    await sheet.getByRole("button", { name: "docs-site" }).click();
    await expect(sheet.getByRole("group", { name: "Active filters" }).getByText("Team: Docs lead")).toBeVisible();
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-phone-team.png` });
    }
    await page.keyboard.press("Escape");
    await expect(dash(page).getByRole("button", { name: "Filter" })).toHaveAttribute("aria-pressed", "true");
    const tabs = dash(page).getByRole("tablist", { name: "Lanes" });
    await tabs.getByRole("tab", { name: /Ready/ }).click();
    await expect(card(page, "Endpoint examples")).toBeInViewport();
    await expect(card(page, "Changelog sweep")).toHaveCount(0);
    // Kept across a reload.
    await page.reload();
    await expect(dash(page).getByRole("button", { name: "Filter" })).toHaveAttribute("aria-pressed", "true");
    await dash(page).getByRole("button", { name: "Filter" }).click();
    await sheet.getByRole("group", { name: "Active filters" }).getByRole("button", { name: "Clear" }).click();
    await expect(sheet.getByRole("group", { name: "Active filters" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await tabs.getByRole("tab", { name: /Ready/ }).click();
    await card(page, "API reference lead").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Show team" }).click();
    await expect(card(page, "Endpoint examples")).toBeVisible();
    await expect(card(page, "Docs lead")).toHaveCount(0);
  });
});

test.describe("many agents", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("120 more cards still move smoothly between lanes", async ({ page }) => {
    await fetch(`${MOCK}/reset`);
    await open(page, "#/");
    await fetch(`${MOCK}/many?n=120`);
    await expect(lane(page, "Working").getByRole("group", { name: "Agent 001" })).toBeVisible({ timeout: 15_000 });
    await expect.poll(() => dash(page).getByRole("group").count()).toBeGreaterThan(120);
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-desktop-120.png` });
    }
    // Times every frame, idle and then while Agent 003, ready, starts working and moves lanes.
    const time = (n: number) =>
      page.evaluate(
        (n) =>
          new Promise<{ frames: number[]; long: number[] }>((resolve) => {
            const frames: number[] = [];
            const long: number[] = [];
            const watch = new PerformanceObserver((list) => long.push(...list.getEntries().map((e) => e.duration)));
            watch.observe({ type: "longtask" });
            let last = performance.now();
            const tick = (t: number) => {
              frames.push(t - last);
              last = t;
              if (frames.length < n) requestAnimationFrame(tick);
              else {
                watch.disconnect();
                resolve({ frames: frames.slice(1), long });
              }
            };
            requestAnimationFrame(tick);
          }),
        n,
      );
    const sum = ({ frames, long }: { frames: number[]; long: number[] }) => {
      const sorted = [...frames].sort((a, b) => a - b);
      return { mean: frames.reduce((a, b) => a + b, 0) / frames.length, p95: sorted[Math.floor(sorted.length * 0.95)], worst: sorted.at(-1)!, long };
    };
    const idle = sum(await time(60));
    const moving = time(90);
    await fetch(`${MOCK}/state?topic=many2&state=running`);
    const move = sum(await moving);
    await expect(lane(page, "Working").getByRole("group", { name: "Agent 003" })).toBeVisible();
    const line = (name: string, f: ReturnType<typeof sum>) => `${name}: mean ${f.mean.toFixed(1)} ms, p95 ${f.p95.toFixed(1)} ms, worst ${f.worst.toFixed(1)} ms, long tasks [${f.long.map((d) => d.toFixed(0)).join(", ")}]`;
    console.log(line("idle with 120+ cards", idle));
    console.log(line("lane move with 120+ cards", move));
    test.info().annotations.push({ type: "frames", description: `${line("idle", idle)}; ${line("move", move)}` });
    // Against the page's own idle frames, so a busy host fails neither.
    expect(move.p95).toBeLessThanOrEqual(Math.max(34, idle.p95 * 1.5));
  });
});
