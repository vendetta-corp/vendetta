// On a phone nothing may scroll sideways: not the page, and no box inside it. Serves dist/
// and checks every page at 360, 390, and 430 wide. Run after a build: bun run check:overflow.
// CHROME_PATH names the browser; without it Playwright's own Chromium is used.
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { chromium } from "playwright-core";

const dist = path.resolve("dist");
if (!fs.existsSync(dist)) {
  console.error("check:overflow: no dist/ here; run `bun run build` first");
  process.exit(1);
}
const types = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".svg": "image/svg+xml", ".png": "image/png", ".jpg": "image/jpeg", ".webp": "image/webp", ".mp4": "video/mp4", ".woff2": "font/woff2" };
const server = http.createServer((request, response) => {
  let file = path.join(dist, decodeURIComponent(new URL(request.url, "http://x").pathname));
  if (!file.startsWith(dist)) return response.writeHead(403).end();
  if (fs.existsSync(file) && fs.statSync(file).isDirectory()) file = fs.existsSync(path.join(file, "index.html")) ? path.join(file, "index.html") : file.replace(/\/$/, "") + ".html";
  if (!fs.existsSync(file) && fs.existsSync(file + ".html")) file += ".html";
  if (!fs.existsSync(file)) return response.writeHead(404).end("not found");
  response.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(response);
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;
const pages = fs.readdirSync(dist).filter((name) => name.endsWith(".html")).map((name) => (name === "index.html" ? "/" : "/" + name.replace(/\.html$/, "")));

const browser = await chromium.launch(process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : {});
const found = [];
for (const width of [360, 390, 430]) {
  const context = await browser.newContext({ viewport: { width, height: 844 } });
  for (const page of pages) {
    const tab = await context.newPage();
    const reply = await tab.goto(base + page, { waitUntil: "load" });
    if (!reply?.ok() && page !== "/404") found.push(`${page}: HTTP ${reply?.status()}`);
    const here = await tab.evaluate(() => {
      const out = [];
      if (document.documentElement.scrollWidth > innerWidth) out.push(`the page is ${document.documentElement.scrollWidth} wide`);
      for (const el of document.querySelectorAll("body *")) {
        if (!el.offsetParent) continue;
        if ((el.closest("details:not([open])") && !el.matches("details, summary")) || el.closest("dialog:not([open])") || el.closest(".sr")) continue;
        const style = getComputedStyle(el);
        const box = el.getBoundingClientRect();
        const name = `${el.tagName.toLowerCase()}${el.className && typeof el.className === "string" ? "." + el.className.trim().replace(/\s+/g, ".") : ""}`;
        if (box.width > 0 && (box.right > innerWidth + 0.5 || box.left < -0.5) && style.position !== "absolute") out.push(`${name} reaches ${Math.round(box.left)}..${Math.round(box.right)}`);
        if (el.scrollWidth > el.clientWidth + 1 && /(auto|scroll)/.test(style.overflowX)) out.push(`${name} scrolls sideways (${el.scrollWidth} in ${el.clientWidth})`);
      }
      return [...new Set(out)].slice(0, 6);
    });
    for (const line of here) found.push(`${page} at ${width}: ${line}`);
    await tab.close();
  }
  await context.close();
}
await browser.close();
server.close();
if (found.length) {
  console.error(`Sideways overflow on a phone:\n  ${found.join("\n  ")}`);
  process.exit(1);
}
console.log(`overflow: none on ${pages.length} pages at 360, 390, and 430 wide`);
