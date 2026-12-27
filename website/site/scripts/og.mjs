// Renders one 1200x630 link preview per page into public/og, with headless Chrome: the page's
// headline as it stands there, on a wash of its colour. Run after a headline changes: bun run og
import { chromium } from "playwright-core";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

// A colour and its words' ink (web/src/styles/tokens.css, shared/look.css).
const live = ["#16955c", "#0e7747"], ready = ["#2f74e6", "#1f62d0"], ask = ["#d18a00", "#8f5e00"], agent = ["#c2417c", "#a8305f"], think = ["#7a52dd", "#6540c4"], web = ["#0d8594", "#0b6b78"];
// The headline, "|" where its second tone starts, and the page's colour; one with none opens in green and blue.
const pages = {
  home: ["Remote control for| the agents on your computer"],
  developers: ["Run agents in every project| and answer them from the train", live],
  founders: ["Give the company's recurring work| to a team of agents", agent],
  friends: ["Build something together,| each from your own phone", ready],
  families: ["A grocery list an agent keeps,| on both your phones", ask],
  video: ["Edit a video with an agent,| and review every cut from your phone", think],
  "use-cases": ["What people do| with Vendetta"],
  install: ["Install| Vendetta"],
  security: ["What runs| where", web],
  invited: ["You've been invited| to Vendetta", agent],
  press: ["Press| kit"],
  privacy: ["Privacy", web],
  licence: ["Licence"],
  changelog: ["Changes"],
  plugins: ["Plugins| for Vendetta", think],
  workflows: ["Workflows", agent],
  404: ["Remote control for| the agents on your computer"],
};

const shared = path.resolve("../shared");
const logo = fs
  .readFileSync(path.join(shared, "logo.svg"), "utf8")
  .replace(/<style>[\s\S]*?<\/style>/, "")
  .replace('class="v"', 'fill="#15171b"')
  .replace('class="v"', 'fill="#15171b"')
  .replace('class="cursor"', 'fill="#d6293e"');
const text = (s) => s.replace(/&/g, "&amp;");

const html = (headline, tone) => {
  const [first, second] = headline.split("|");
  const [from, to, ink] = tone ? [tone[0], tone[0], tone[1]] : [live[0], ready[0], ready[1]];
  return `<!doctype html><meta charset="utf-8"><style>
@font-face { font-family: Inter; font-weight: 100 900; src: url("${pathToFileURL(path.join(shared, "fonts/inter-latin-opsz-normal.woff2")).href}"); }
* { margin: 0; box-sizing: border-box; }
body { width: 1200px; height: 630px; padding: 72px 80px; display: flex; flex-direction: column; color: #15171b;
  font-family: Inter; font-optical-sizing: auto; font-feature-settings: "ss03", "cv11";
  background: radial-gradient(60% 90% at 4% 0%, color-mix(in oklab, ${from} 38%, transparent), transparent 74%),
    radial-gradient(56% 84% at 100% 100%, color-mix(in oklab, ${to} 22%, transparent), transparent 74%), #f7f7fa; }
svg { width: 118px; height: 77px; margin-left: -5px; }
h1 { margin-top: auto; max-width: 1000px; font-weight: 640; font-size: 84px; line-height: 1.03; letter-spacing: -0.042em; text-wrap: balance; }
h1 span:first-child:not(:only-child) { color: ${ink}; }
p { margin-top: 40px; display: flex; justify-content: space-between; font-size: 27px; font-weight: 550; letter-spacing: -0.012em; color: #4a515b; }
</style>${logo}<h1><span>${text(first)}</span>${second ? `<span>${text(second)}</span>` : ""}</h1><p><span>vendetta.sh</span><span>Free and open source</span></p>`;
};

fs.mkdirSync("public/og", { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable" });
const page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
const tmp = path.resolve("node_modules/.og.html");
for (const [name, [headline, tone]] of Object.entries(pages)) {
  fs.writeFileSync(tmp, html(headline, tone));
  await page.goto(pathToFileURL(tmp).href);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: `public/og/${name}.png` });
}
await browser.close();
fs.rmSync(tmp);
console.log(`wrote ${Object.keys(pages).length} images to public/og`);
