// The overview's dashboard where motion and layout matter: cards travelling between lanes, presses while they move,
// frame times with many cards, and a narrow phone's lines. The rest: src/ui/dashboard.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, sentFrames, test } from "./helpers";

const SHOTS = process.env.SHOTS;

const dash = (page: Page) => page.getByRole("main", { name: "Overview" });
const lane = (page: Page, name: string) => dash(page).getByRole("region", { name, exact: true });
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

  test("moves a card to its new lane when the agent changes state, animated", async ({ page }) => {
    await open(page, "#/p/dashboard/overview");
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

  test("a double click on a card's answer answers that card alone", async ({ page }) => {
    const presses = sentFrames(page, ["press"]);
    await open(page, "#/p/dashboard/overview");
    const waiting = lane(page, "Needs you").locator(".dash-card:has(.dash-answer)");
    const before = await waiting.count();
    expect(before).toBeGreaterThan(1);
    await waiting.first().locator(".dash-answer").first().dblclick();
    await expect(waiting).toHaveCount(before - 1);
    await settled(page);
    expect(presses).toHaveLength(1);
  });

  test("sorts by last reply newest first, defaults to Hide muted, manages inline, and opens Projects", async ({ page }) => {
    await fetch(`${MOCK}/reset`);
    await open(page, "#/p/dashboard/overview");
    const readyTitles = () => lane(page, "Ready").locator(".dash-card__title").allTextContents();

    // Hide muted is selected by default; Resumed audit is hidden.
    const mutedToggle = dash(page).getByRole("radiogroup", { name: "Hide muted or Show muted" });
    await expect(mutedToggle.getByRole("radio", { name: "Hide muted" })).toHaveAttribute("aria-checked", "true");
    await expect(dash(page).getByRole("group", { name: "Resumed audit" })).toHaveCount(0);

    // Sort stability & reply ordering: Product photos receives newest reply, Checkout copy gets todo update (doesn't jump), then newer reply (jumps to top).
    const base = Date.now();
    await fetch(`${MOCK}/say?topic=t4&ts=${base + 100}&text=${encodeURIComponent("Older finished reply")}`);
    await fetch(`${MOCK}/say?topic=t5&ts=${base + 200}&text=${encodeURIComponent("Longer reply about product photos: resized every hero shot, compressed thumbnails, and uploaded all variants cleanly.")}`);
    await expect.poll(async () => {
      const titles = await readyTitles();
      return titles.indexOf("Product photos") < titles.indexOf("Checkout copy");
    }).toBe(true);
    await fetch(`${MOCK}/todo?topic=t4&done=1&total=2`);
    await expect(lane(page, "Ready").getByRole("group", { name: "Checkout copy" }).locator(".dash-todo")).toHaveText("1/2");
    expect((await readyTitles()).indexOf("Product photos")).toBeLessThan((await readyTitles()).indexOf("Checkout copy"));
    await fetch(`${MOCK}/say?topic=t4&ts=${base + 300}&text=${encodeURIComponent("Latest reply from Checkout copy")}`);
    await expect.poll(async () => (await readyTitles())[0]).toBe("Checkout copy");

    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-overview-desktop.png` });
    }

    // Inline reply expand + inline composer on Product photos.
    const photos = lane(page, "Ready").getByRole("group", { name: "Product photos" });
    await photos.getByRole("button", { name: "Read more" }).click();
    await expect(photos.locator(".dash-card__opened")).toBeVisible();
    await photos.getByRole("button", { name: "Reply to Product photos" }).click();
    await photos.getByRole("textbox", { name: "Message to Product photos" }).fill("Looks great, wrap up");
    await photos.getByRole("button", { name: "Send" }).click();
    await expect(photos.getByRole("textbox", { name: "Message to Product photos" })).toHaveCount(0);

    // Pin & Mute from card menu + persist Show muted across reload.
    await lane(page, "Ready").getByRole("group", { name: "Checkout copy" }).getByRole("button", { name: "Actions for Checkout copy" }).click();
    await page.getByRole("menuitem", { name: "Pin" }).click();
    await expect(lane(page, "Ready").getByRole("group", { name: "Checkout copy" }).locator('[aria-label="Pinned"]')).toBeVisible();

    await mutedToggle.getByRole("radio", { name: "Show muted" }).click();
    await expect(dash(page).getByRole("group", { name: "Resumed audit" })).toBeVisible();
    if (SHOTS) {
      await settled(page);
      await page.screenshot({ path: `${SHOTS}/web-overview-muted-shown.png` });
    }
    await page.reload();
    await expect(dash(page).getByRole("radiogroup", { name: "Hide muted or Show muted" }).getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true");
    await expect(dash(page).getByRole("group", { name: "Resumed audit" })).toBeVisible();

    // Open Projects subpage & pin a project.
    await dash(page).getByRole("button", { name: "Projects" }).first().click();
    const projects = page.getByRole("main", { name: "Projects" });
    await expect(projects.getByRole("heading", { level: 1, name: "Projects" })).toBeVisible();
    await projects.getByRole("button", { name: "Actions for acme-art.shop" }).click();
    await page.getByRole("menuitem", { name: "Pin project" }).click();
    await expect(projects.getByRole("button", { name: /^acme-art\.shop / })).toContainText("Pinned");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-projects-desktop.png` });
  });

});

test("on a narrow phone what is coming gives way to its own line's project alone", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 800 });
  await open(page, "#/overview");
  const lines = page.getByRole("main").locator(".when-line");
  await expect(lines.filter({ hasText: "Review the iOS build" })).toBeVisible();
  const read = await lines.evaluateAll((all) =>
    all.map((line) => {
      const title = line.querySelector(".item__title")!;
      const free = line.querySelector(".item__end")!.getBoundingClientRect().left - title.getBoundingClientRect().right;
      return { title: title.textContent, cut: title.scrollWidth > title.clientWidth, free: Math.round(free) };
    }),
  );
  expect(read.some((line) => line.cut), "one too long for its line").toBe(true);
  expect(read.filter((line) => line.cut && line.free > 12)).toEqual([]);
});

test.describe("many agents", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("120 more cards still move smoothly between lanes", async ({ page }) => {
    await fetch(`${MOCK}/reset`);
    await open(page, "#/p/dashboard/overview");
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
