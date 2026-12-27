// Screenshots of the running dev server against the mock endpoint, at the sizes we design for.
//   bun scripts/shots.ts [route ...] [--out dir] [--sizes 1280x800,1920x1080,5120x2160] [--light]
import { chromium } from "@playwright/test";

const args = process.argv.slice(2);
const flag = (name: string) => {
  const i = args.indexOf(name);
  return i >= 0 ? args.splice(i, 2)[1] : undefined;
};
const out = flag("--out") ?? "shots";
const sizes = (flag("--sizes") ?? "1280x800,1920x1080,5120x2160").split(",").map((s) => s.split("x").map(Number));
const light = args.includes("--light") ? (args.splice(args.indexOf("--light"), 1), true) : false;
const base = process.env.WEB ?? "http://localhost:5180/";
const routes = args.length ? args : ["#/topic/t1"];

const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable" });
for (const [width, height] of sizes) {
  const context = await browser.newContext({ viewport: { width, height }, colorScheme: light ? "light" : "dark" });
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("pageerror", e.message));
  page.on("console", (m) => m.type() === "error" && console.error("console", m.text()));
  await page.goto(base);
  await page.evaluate((prefs) => {
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }]));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`vendetta.${k}`, v);
  }, JSON.parse(process.env.PREFS ?? "{}"));
  for (const route of routes) {
    await page.goto(base + route);
    await page.reload();
    await page.waitForTimeout(1500);
    const name = `${out}/${route.replace(/[#/]+/g, "_").replace(/^_|_$/g, "") || "home"}-${width}x${height}${light ? "-light" : ""}.png`;
    await page.screenshot({ path: name });
    console.log(name);
  }
  await context.close();
}
await browser.close();
