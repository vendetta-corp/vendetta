// The overview's dashboard where motion matters: cards travelling between lanes, and frame times
// with many cards. The rest: src/ui/dashboard.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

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
