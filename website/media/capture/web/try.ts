// A rehearsal: bun try.ts WORLD ROUTE desk|phone OUT.png 'await page.…'   (1x; `page`, `beat`, `hook`, `sleep` in scope)
import { beat, down, hook, launch, open, sleep, up } from "./lib";
const [world, route, size, out, code] = process.argv.slice(2);
await up(world);
const b = await launch();
const page = await open(b, size === "phone" ? { w: 390, h: 844, scale: 1, phone: true, route } : size.includes("x") ? { w: Number(size.split("x")[0]), h: Number(size.split("x")[1]), scale: 1, route } : { w: 1440, h: 900, scale: 1, route });
try {
  await new (Object.getPrototypeOf(async () => {}).constructor)("page", "beat", "hook", "sleep", code ?? "")(page, beat, hook, sleep);
} catch (e) {
  console.error(String(e).slice(0, 600));
}
await page.screenshot({ path: out });
await b.close();
down();
process.exit(0);
