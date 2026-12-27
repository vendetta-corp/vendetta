// A read-only look at the web client against a live endpoint. Every frame that
// could change anything (sends, presses, read markers, presence, queue, tasks,
// schedule or agent changes, narration) is dropped before it leaves the page.
//   VENDETTA_APP=ws://127.0.0.1:8743 bunx vite --port 5182 &
//   bun scripts/live.ts --code PAIRCODE --out dir [--sizes 1920x1080] [routes…]
import { chromium } from "@playwright/test";

const args = process.argv.slice(2);
const flag = (name: string) => {
  const i = args.indexOf(name);
  return i >= 0 ? args.splice(i, 2)[1] : undefined;
};
const code = flag("--code");
const token = flag("--token");
const out = flag("--out") ?? "live";
const sizes = (flag("--sizes") ?? "1920x1080").split(",").map((s) => s.split("x").map(Number));
const base = process.env.WEB ?? "http://localhost:5182/";
const routes = args.length ? args : ["#/"];

const READS = new Set(["pair", "hello", "ping", "fetch", "tasks"]);
function allowed(frame: { type?: string; action?: string }): boolean {
  if (READS.has(frame.type ?? "")) return true;
  if (frame.type === "schedule") return frame.action === "list" || frame.action === "history";
  if (frame.type === "agents") return frame.action === "projects" || frame.action === "history" || frame.action === "overview";
  return false;
}

const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable" });
let paired = token;
for (const [width, height] of sizes) {
  const context = await browser.newContext({ viewport: { width, height }, colorScheme: "dark" });
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("pageerror", e.message));
  await page.routeWebSocket(/\/v1$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((message) => {
      const frame = JSON.parse(String(message));
      if (frame.type === "pair") frame.device_name = "Web client check (read-only)";
      if (allowed(frame)) server.send(JSON.stringify(frame));
      else if (frame.type !== "presence") console.log("blocked", frame.type, frame.action ?? "");
    });
    server.onMessage((message) => {
      // Long frames arrive deflated; only the short `paired` frame matters here.
      if (typeof message === "string") {
        const frame = JSON.parse(message);
        if (frame.type === "paired") paired = frame.token;
      }
      ws.send(message);
    });
  });
  await page.goto(base);
  if (paired) {
    await page.evaluate((t) => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: t }])), paired);
    await page.reload();
  } else if (code) {
    await page.getByLabel("Pairing code").fill(code);
    await page.getByRole("button", { name: "Pair", exact: true }).last().click();
  }
  await page.waitForSelector('[data-link="online"]', { state: "attached", timeout: 15000 });
  for (const route of routes) {
    await page.goto(base + route);
    await page.waitForTimeout(2500);
    const name = `${out}/live-${route.replace(/[#/]+/g, "_").replace(/^_|_$/g, "") || "home"}-${width}x${height}.png`;
    await page.screenshot({ path: name });
    console.log(name);
  }
  if (process.env.DUMP) {
    console.log(JSON.stringify(await page.evaluate(() => [...document.querySelectorAll(".sidebar .row__link")].map((a) => a.getAttribute("href")))));
  }
  await context.close();
}
console.log("token", paired ? "kept for reuse" : "none");
if (paired) await Bun.write(`${out}/token`, paired);
await browser.close();
