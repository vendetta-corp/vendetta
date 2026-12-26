// What the promo's page camera needs from the web client, on the mock's demo worlds:
// a full-window texture, the same window with its cards hidden (a backplate), a cutout of
// every card, and layout.json with each element's box in the window's CSS pixels.
//   bun media/films/promo/capture.ts   (DRAFT=DIR: at 1x, into DIR/promo)
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DRAFT, checkLeaks, down, launch, note, open, settled, up } from "../../capture/web/lib";

const OUT = DRAFT ? join(DRAFT, "promo") : join(import.meta.dir, "assets/textures");
const W = 1440;
const H = 810;
const SCALE = 3;
const HERO_SCALE = 8;

interface Box { x: number; y: number; w: number; h: number }
const boxes = (page: any, selector: string, key: string): Promise<Record<string, Box>> =>
  page.evaluate(
    ([selector, key]: [string, string]) => {
      const out: Record<string, { x: number; y: number; w: number; h: number }> = {};
      document.querySelectorAll(selector).forEach((el, i) => {
        const r = el.getBoundingClientRect();
        const name = key === "#" ? String(i) : (el.getAttribute(key) ?? String(i)).replace(/^agent:/, "");
        out[name] = { x: r.x, y: r.y, w: r.width, h: r.height };
      });
      return out;
    },
    [selector, key],
  );

async function overview(browser: any, world: string, hero: string[]) {
  await up(world);
  const dir = join(OUT, world);
  mkdirSync(dir, { recursive: true });
  const page = await open(browser, { w: W, h: H, scale: SCALE, route: "#/p/dashboard/overview" });
  await settled(page);
  await page.waitForTimeout(800);
  await page.screenshot({ path: join(dir, "page.png") });
  await note(`promo-${world}`, page);
  const cards = await boxes(page, ".dash-card[data-card]", "data-card");
  const titles: Record<string, string> = await page.evaluate(() => Object.fromEntries([...document.querySelectorAll(".dash-card[data-card]")].map((el) => [el.getAttribute("data-card")!.replace(/^agent:/, ""), el.getAttribute("aria-label") ?? ""])));
  const lanesOf: Record<string, string> = await page.evaluate(() => Object.fromEntries([...document.querySelectorAll(".dash-card[data-card]")].map((el) => [el.getAttribute("data-card")!.replace(/^agent:/, ""), el.getAttribute("data-lane") ?? ""])));
  const layout = {
    world, pageW: W, pageH: H, scale: SCALE,
    main: (await boxes(page, "main.dash", "#"))["0"],
    lanes: await boxes(page, ".dash-lane", "aria-label"),
    laneHeads: await boxes(page, ".dash-lane__head", "#"),
    cards: Object.fromEntries(Object.entries(cards).map(([id, box]) => [id, { ...box, title: titles[id], lane: lanesOf[id] }])),
    answers: await boxes(page, ".dash-answer", "#"),
    strip: (await boxes(page, ".dash-strip", "#"))["0"],
  };
  for (const id of Object.keys(cards)) {
    await page.locator(`.dash-card[data-card="agent:${id}"]`).screenshot({ path: join(dir, `card-${id}.png`) });
  }
  await page.addStyleTag({ content: ".dash-card,.dash-tree__toggle{visibility:hidden !important}" });
  await page.waitForTimeout(200);
  await page.screenshot({ path: join(dir, "backplate.png") });
  await page.context().close();
  if (hero.length) {
    const close = await open(browser, { w: W, h: H, scale: HERO_SCALE, route: "#/p/dashboard/overview" });
    await settled(close);
    await close.waitForTimeout(800);
    for (const id of hero) await close.locator(`.dash-card[data-card="agent:${id}"]`).screenshot({ path: join(dir, `hero-${id}.png`) });
    // The harness marks as the cards show them, for the caption that names them.
    for (const provider of ["claude", "codex", "omp", "opencode", "agy"]) {
      const mark = close.locator(`.dash-card .provider-icon[data-provider="${provider}"]`).first();
      if (await mark.count()) await mark.screenshot({ path: join(dir, `mark-${provider}.png`), omitBackground: true });
    }
    await close.context().close();
  }
  writeFileSync(join(dir, "layout.json"), JSON.stringify(layout, null, 1) + "\n");
  console.log(world, Object.keys(cards).length, "cards");
}

const browser = await launch();
await overview(browser, "promo", ["k-t2", "k-t3"]);
await browser.close();
down();
checkLeaks();
process.exit(0);
