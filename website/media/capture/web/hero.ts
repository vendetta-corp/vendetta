// The pictures in the home page's hero map: bun media/capture/web/hero.ts [name-part]
// The web's come from the mock here, the iPhone's from its published still; the terminal's are
// not retaken here. Dark is NAME.webp, light NAME-light.webp, both at the size the map lays out. DRAFT=DIR writes them there instead.
import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DRAFT, PUBLIC, SITE, type OpenOptions, type Page, WORK, beat, checkLeaks, down, launch, note, open, settled, up } from "./lib";

const only = process.argv[2];
const OUT = DRAFT ?? join(SITE, "site/public/hero");
const RAW = join(WORK, "hero");
mkdirSync(OUT, { recursive: true });
mkdirSync(RAW, { recursive: true });
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The theme being taken; `write` names its pictures by it. */
let scheme: "dark" | "light" = "dark";
/** SOURCE scaled to the width of SIZE ("WxH") and cut to its height from the top, as NAME.webp. */
const write = (name: string, source: string, size: string) => {
  if (scheme === "light") name += "-light";
  execFileSync("magick", [source, "-resize", `${size.split("x")[0]}x`, "-gravity", "north", "-background", "none", "-extent", size, "-quality", "86", join(OUT, `${name}.webp`)]);
  console.log("hero", name);
};
type Box = { x: number; y: number; width: number; height: number };
type Take = { name: string; world: string; route: string; view: OpenOptions; shoot: (page: Page, file: (name: string) => string) => Promise<void> };

/** The agent's words about the change stay in view, with the code above them. */
const thread = async (page: Page) => {
  await page.getByText("Key charges by the webhook").first().click();
  const words = page.getByText("What happens when two retries claim the event").first();
  await words.waitFor();
  return words;
};

const takes: Take[] = [
  {
    name: "web", world: "showcase", route: "#/topic/chief", view: { w: 1440, h: 900, scale: 2 },
    shoot: async (page, file) => {
      await page.locator(".list-head__menu").click();
      await page.getByRole("menu").getByText("By project").click();
      await sleep(800);
      await page.mouse.move(900, 500);
      await settled(page);
      await page.screenshot({ path: file("web") });
      await page.screenshot({ path: file("web-corner"), clip: { x: 0, y: 0, width: 792, height: 660 } });
      write("web-full", file("web"), "2000x1250");
      write("q-web", file("web"), "1100x688");
      write("z-web", file("web-corner"), "1000x833");
    },
  },
  {
    name: "secret-card", world: "dev", route: "#/topic/t1", view: { w: 470, h: 900, scale: 3, phone: true },
    shoot: async (page, file) => {
      await beat("secret");
      const card = page.getByTestId("secret-card").last();
      await card.waitFor();
      await settled(page);
      await card.screenshot({ path: file("secret-card") });
      write("secret-card", file("secret-card"), "700x479");
    },
  },
  {
    name: "diff", world: "showcase", route: "#/p/diff/changes", view: { w: 390, h: 848, scale: 3, phone: true },
    shoot: async (page, file) => {
      const words = await thread(page);
      const move = async (top: number) => {
        await words.evaluate((element: Element, top: number) => {
          let box = element.parentElement;
          while (box && !(box.scrollHeight > box.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(box).overflowY))) box = box.parentElement;
          if (box) box.scrollTop += element.getBoundingClientRect().top - top;
        }, top);
        await sleep(500);
      };
      await move(560);
      await page.screenshot({ path: file("diff-full") });
      write("diff-full", file("diff-full"), "520x1131");
      const at = (await words.boundingBox()) as Box;
      await page.screenshot({ path: file("diff-card"), clip: { x: 10, y: at.y - 108, width: 370, height: 352.6 } });
      write("diff-card", file("diff-card"), "700x667");
    },
  },
];

const browser = await launch();
for (const take of takes) {
  if (only && !take.name.includes(only)) continue;
  for (scheme of ["dark", "light"] as const) {
    await up(take.world);
    const page = await open(browser, { ...take.view, route: take.route, scheme });
    await take.shoot(page, (name) => join(RAW, `${name}-${scheme}.png`));
    await note(`hero-${take.name}`, page);
    await page.context().close();
  }
}
if (!only || "ios".includes(only)) {
  // Published with its corners cut; the map cuts its own.
  for (scheme of ["dark", "light"] as const) {
    const still = join(PUBLIC, `beat-company-${scheme}.png`);
    write("ios-full", still, "700x1518");
    write("q-ios", still, "400x867");
  }
}
await browser.close();
down();
checkLeaks();
process.exit(0);
