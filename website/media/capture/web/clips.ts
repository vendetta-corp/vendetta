// The web clips, recorded frame by frame: bun media/capture/web/clips.ts [slug ...]
import { Clip, PHONE, checkLeaks, down, launch, up, beat, hook, sleep } from "./lib";

const DESK = { w: 1440, h: 900, scale: 1.5 };
const web = { surface: "web", frame: "browser" } as const;
const phone = { surface: "web-phone", frame: "phone" } as const;
type Shot = { world: string; run: (browser: any, slug: string) => Promise<void> };
export const clips: Record<string, Shot> = {};

clips["question-buttons-web"] = {
  world: "dev",
  async run(browser, slug) {
    const c = await Clip.start(browser, slug, { ...PHONE, route: "#/topic/t2" });
    await c.run(0.3);
    c.hold(2);
    await c.click(c.page.getByRole("radio", { name: /Redis/ }), 1);
    await c.untilVisible(c.page.getByRole("main").getByText("Redis it is"), 6);
    await c.pointer(false);
    await c.untilGone(c.page.getByText("Answer submitted."));
    await c.run(0.5);
    c.hold(2.5);
    await c.finish({ ...phone, alt: "In the web client on a phone, an agent asks where the limiter should keep its counters; Redis is tapped and the agent carries on" }, { poster: 1 });
  },
};

clips["approval-web"] = {
  world: "dev",
  async run(browser, slug) {
    const c = await Clip.start(browser, slug, { ...PHONE, route: "#/topic/t3" });
    await c.run(0.3);
    c.hold(2.8);
    await c.click(c.page.getByRole("button", { name: "Allow once" }), 1);
    await c.untilVisible(c.page.getByRole("main").getByText("Allowed").first(), 6);
    await c.pointer(false);
    await c.until(async () => (await c.page.getByText("Ready").count()) > 0, 8);
    await c.run(0.8);
    c.hold(2.5);
    await c.finish({ ...phone, alt: "In the web client on a phone, an approval card shows the migration command an agent wants to run; Allow once is tapped and the agent continues" }, { poster: 1 });
  },
};

clips["overview-answer"] = {
  world: "dev",
  async run(browser, slug) {
    const c = await Clip.start(browser, slug, { ...DESK, route: "#/p/dashboard/overview" });
    await c.run(0.3);
    c.hold(2);
    const card = c.page.locator("main").getByRole("button", { name: "Redis", exact: true });
    await c.click(card, 0.9);
    await c.until(async () => !(await card.isVisible()), 6);
    await c.untilGone(c.page.getByText("Answer submitted."));
    await c.run(1.5);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(2.5);
    await c.finish({ ...web, alt: "On the overview, a question card in the Needs you lane is answered with one click and the agent moves to Working" }, { poster: 1 });
  },
};

if (import.meta.main) {
  const wanted = process.argv.slice(2);
  const browser = await launch();
  const done: string[] = [];
  for (const [slug, shot] of Object.entries(clips)) {
    if (wanted.length && !wanted.includes(slug)) continue;
    await up(shot.world);
    await sleep(300);
    await shot.run(browser, slug);
    done.push(slug);
  }
  await browser.close();
  down();
  checkLeaks(done);
  process.exit(0);
}
