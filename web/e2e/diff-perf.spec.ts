// How a big change draws: the mock's `change-cbig1`, a 50,000-line generated
// file whose hunks come on request and 2,500 small files, and its 2,000 commits.
// Records long tasks and frame times while it opens, while the big file expands,
// and while it scrolls through, and prints them. `PERF_INLINE=1` sends the change
// as an older plugin did (every hunk on the page, the tree in one node), to
// measure against. Run on its own: `bunx playwright test e2e/diff-perf.spec.ts --project=chrome`.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const BIG = "packages/api/src/schema.generated.ts";
const INLINE = !!process.env.PERF_INLINE;
/** No task while scrolling steadily may take longer than this. */
const LONG_TASK_MAX = 200;
/** Nor any while jumping through the whole file, or adding 200 rows, longer than this. */
const JUMP_TASK_MAX = 600;

test.use({ viewport: { width: 1280, height: 800 } });
test.describe.configure({ timeout: 240_000 });

/** Long tasks and frames, from the moment the page loads. */
async function watch(page: Page) {
  await page.addInitScript(() => {
    const perf = { tasks: [] as { start: number; duration: number }[] };
    (window as unknown as { perf: typeof perf }).perf = perf;
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) perf.tasks.push({ start: e.startTime, duration: e.duration });
    }).observe({ type: "longtask", buffered: true });
  });
}

const now = (page: Page) => page.evaluate(() => performance.now());

/** The long tasks between two moments: how many, the longest, and their total. */
async function tasksBetween(page: Page, from: number, to: number) {
  const tasks = await page.evaluate(([a, b]) => (window as unknown as { perf: { tasks: { start: number; duration: number }[] } }).perf.tasks.filter((t) => t.start >= a && t.start <= b), [from, to]);
  return { count: tasks.length, longest: Math.round(Math.max(0, ...tasks.map((t) => t.duration))), total: Math.round(tasks.reduce((n, t) => n + t.duration, 0)) };
}

const frames = (deltas: number[]) => {
  const sorted = [...deltas].sort((a, b) => a - b);
  const at = (q: number) => Math.round(sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))] * 10) / 10;
  return { frames: deltas.length, p50: at(0.5), p95: at(0.95), max: Math.round(sorted.at(-1) ?? 0), over50: deltas.filter((d) => d > 50).length };
};

/** Up to three passes of `measure`, until one's longest task is under `max`: the best, and each pass's longest. */
async function best<T extends { tasks: { longest: number } }>(measure: () => Promise<T>, max: number) {
  const passes: T[] = [];
  while (passes.length < 3 && !passes.some((p) => p.tasks.longest < max)) passes.push(await measure());
  const chosen = passes.reduce((a, b) => (b.tasks.longest < a.tasks.longest ? b : a));
  return { ...chosen, passes: passes.map((p) => p.tasks.longest) };
}

/** Waits for the browser to be idle: two frames with nothing between. */
// sleep-ok: a benchmark lets the page paint and settle between measured steps.
const settle = (page: Page) => page.evaluate(() => new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 50)))));

test("a 50,000-line file and 2,500 files open, expand, and scroll without long tasks", async ({ page }) => {
  await watch(page);
  await open(page, "#/");
  if (INLINE) await fetch(`${MOCK}/diff?perf=inline`);
  const report: Record<string, unknown> = { renderer: INLINE ? "inline page" : "lazy page" };

  // Open: the page, its tree in parts, and every file's header.
  let start = await now(page);
  await page.evaluate(() => (location.hash = "#/p/diff/change-cbig1"));
  // Plain selectors: finding by role walks the whole page each time, which on this one takes seconds of the page's own time.
  const main = page.locator("main.dash");
  const big = main.locator(`section.ui-file[aria-label="${BIG}"]`);
  await expect(big).toBeAttached({ timeout: 60_000 });
  await expect(main.locator(".ui-file")).toHaveCount(2501, { timeout: 60_000 });
  await settle(page);
  let end = await now(page);
  report.open = { ms: Math.round(end - start), tasks: await tasksBetween(page, start, end) };

  // Expand the big file: its hunks come by patch (or are on the page), its first lines draw.
  start = await now(page);
  await big.locator(".ui-file__toggle").click();
  // Waited for as a locator: expect's polling here stalls the page itself for seconds.
  await big.locator(".ui-line").first().waitFor({ timeout: 120_000 });
  const firstLine = await now(page);
  await settle(page);
  end = await now(page);
  report.expand = { firstLineMs: Math.round(firstLine - start), ms: Math.round(end - start), tasks: await tasksBetween(page, start, end), lines: await big.locator(".ui-line").count() };

  // Scroll: steadily through its first lines, a frame at a time, then on through the whole file in jumps.
  // Each is measured up to three times and judged by its best: a busy host stalls any one pass now and
  // then, while a slow renderer is slow every time.
  const scroll = async () => {
    const start = await now(page);
    const steady = await page.evaluate(async (path) => {
      const scroller = document.querySelector<HTMLElement>("main .ui-scroll")!;
      const file = document.querySelector<HTMLElement>(`section.ui-file[aria-label="${CSS.escape(path)}"]`)!;
      scroller.scrollTop += file.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
      const deltas: number[] = [];
      let last = performance.now();
      for (let i = 0; i < 600; i++) {
        await new Promise((r) => requestAnimationFrame(r));
        const t = performance.now();
        deltas.push(t - last);
        last = t;
        scroller.scrollTop += 120;
      }
      return deltas;
    }, BIG);
    return { ...frames(steady), tasks: await tasksBetween(page, start, await now(page)) };
  };
  const jump = async () => {
    const start = await now(page);
    const jumps = await page.evaluate(async (path) => {
      const scroller = document.querySelector<HTMLElement>("main .ui-scroll")!;
      const file = document.querySelector<HTMLElement>(`section.ui-file[aria-label="${CSS.escape(path)}"]`)!;
      const deltas: number[] = [];
      for (let i = 1; i <= 80; i++) {
        const top = file.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
        scroller.scrollTop = top + (file.offsetHeight - scroller.clientHeight) * (i / 80);
        const t = performance.now();
        for (let f = 0; f < 3; f++) await new Promise((r) => requestAnimationFrame(r));
        deltas.push((performance.now() - t) / 3);
      }
      return deltas;
    }, BIG);
    return { ...frames(jumps), tasks: await tasksBetween(page, start, await now(page)) };
  };
  report.scroll = await best(scroll, LONG_TASK_MAX);
  report.jumps = await best(jump, JUMP_TASK_MAX);
  report.drawnLines = await big.locator(".ui-line").count();
  console.log(`diff perf: ${JSON.stringify(report)}`);
  // The end of the file draws: its last line comes on the screen.
  const last = big.locator(".ui-hunk").last();
  await last.evaluate((el) => el.scrollIntoView({ block: "end" }));
  await expect(last.locator(".ui-line").last()).toBeAttached();
  await last.locator(".ui-line").last().scrollIntoViewIfNeeded();
  await expect(last.locator(".ui-line").last()).toBeInViewport();

  test.info().annotations.push({ type: "perf", description: JSON.stringify(report) });
  if (INLINE) return;
  // Scrolling as a person does: no task over 200 ms in the best pass. Jumping 11,000 px a
  // frame across the whole file is far harsher, and a busy host slows it: a looser bound,
  // which the old renderer (tasks over a second) fails.
  expect((report.scroll as { tasks: { longest: number } }).tasks.longest, "the longest task while scrolling").toBeLessThan(LONG_TASK_MAX);
  expect((report.jumps as { tasks: { longest: number } }).tasks.longest, "the longest task while jumping through the file").toBeLessThan(JUMP_TASK_MAX);
});

test("2,000 commits list 200 at a time, each Show more quick", async ({ page }) => {
  await watch(page);
  await open(page, "#/");
  const report: Record<string, unknown> = {};
  let start = await now(page);
  await page.evaluate(() => (location.hash = "#/p/diff/commits-cbig1"));
  const main = page.locator("main.dash");
  const rows = main.locator(".ui-row");
  await expect(rows).toHaveCount(200, { timeout: 30_000 });
  await settle(page);
  let end = await now(page);
  report.open = { ms: Math.round(end - start), tasks: await tasksBetween(page, start, end) };
  const more: { rows: number; ms: number; longest: number }[] = [];
  for (let shown = 200; shown < 2000; shown += 200) {
    start = await now(page);
    await main.locator("button", { hasText: "Show 200 more" }).click();
    await rows.nth(shown + 199).waitFor({ state: "attached", timeout: 30_000 });
    await settle(page);
    end = await now(page);
    more.push({ rows: shown + 200, ms: Math.round(end - start), longest: (await tasksBetween(page, start, end)).longest });
  }
  report.more = more;
  await expect(rows).toHaveCount(2000);
  await expect(main.getByRole("button", { name: /^Show \d+ more$/ })).toHaveCount(0);
  console.log(`commits perf: ${JSON.stringify(report)}`);
  test.info().annotations.push({ type: "perf", description: JSON.stringify(report) });
  expect(Math.max(...more.map((m) => m.longest)), "the longest task adding 200 rows").toBeLessThan(JUMP_TASK_MAX);
});
