// Renders one 1200x630 link preview per page into public/og, with headless Chrome.
// Run after the headlines change: bun run og
import { chromium } from "playwright-core";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

// /tour is headed by its film only once the film exists.
const tourFilm = fs.existsSync(path.resolve("../media/manifest/tour.json"));

const pages = {
  home: "Remote control for the agents on your computer",
  developers: "Run eight agents and answer them from the train",
  founders: "Give the company's recurring work to a team of agents",
  friends: "Build something together, each from your own phone",
  families: "A grocery list an agent keeps, on both your phones",
  video: "Edit a video with an agent, and review every cut from your phone",
  "use-cases": "What people do with Vendetta",
  features: "Everything Vendetta does",
  tour: tourFilm ? "Ninety seconds of Vendetta" : "Vendetta in short clips",
  install: "Install Vendetta",
  pricing: "Free, and you run it",
  security: "What runs where",
  invited: "You've been invited to Vendetta",
  press: "Press kit",
  privacy: "Privacy",
  licence: "Licence",
  changelog: "Changes",
  404: "Remote control for the agents on your computer",
  "waitlist-saved": "Remote control for the agents on your computer",
};

const shared = path.resolve("../shared");
const font = (file) => pathToFileURL(path.join(shared, "fonts", file)).href;
const logo = fs
  .readFileSync(path.join(shared, "logo.svg"), "utf8")
  .replace(/<style>[\s\S]*?<\/style>/, "")
  .replace('class="v"', 'fill="#edeef0"')
  .replace('class="v"', 'fill="#edeef0"')
  .replace('class="cursor"', 'fill="#ff4d5e"');

const html = (headline) => `<!doctype html><meta charset="utf-8"><style>
@font-face { font-family: Plex; font-weight: 500; src: url("${font("ibm-plex-sans-latin-500-normal.woff2")}"); }
@font-face { font-family: Plex; font-weight: 400; src: url("${font("ibm-plex-sans-latin-400-normal.woff2")}"); }
* { margin: 0; box-sizing: border-box; }
body { width: 1200px; height: 630px; background: oklch(16.5% 0.004 264); color: oklch(95% 0.003 264);
  font-family: Plex; padding: 72px 80px; display: flex; flex-direction: column; }
svg { width: 98px; height: 64px; }
h1 { font-weight: 500; font-size: 56px; line-height: 1.1; letter-spacing: -0.02em; max-width: 880px; margin-top: auto; text-wrap: balance; }
p { margin-top: 28px; padding-top: 24px; border-top: 1px solid oklch(26.5% 0.006 264); font-size: 24px; color: oklch(68% 0.008 264); display: flex; justify-content: space-between; }
</style>${logo}<h1>${headline.replace(/&/g, "&amp;")}</h1><p><span>vendetta.sh</span><span>Free and open source</span></p>`;

fs.mkdirSync("public/og", { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable" });
const page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
const tmp = path.resolve("node_modules/.og.html");
for (const [name, headline] of Object.entries(pages)) {
  fs.writeFileSync(tmp, html(headline));
  await page.goto(pathToFileURL(tmp).href);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: `public/og/${name}.png` });
}
await browser.close();
fs.rmSync(tmp);
console.log(`wrote ${Object.keys(pages).length} images to public/og`);
