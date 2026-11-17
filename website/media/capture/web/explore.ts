// A quick look at routes, for rehearsals: bun explore.ts WORLD OUT route[@WxH[@light]] ...   (1x)
import { down, launch, open, up } from "./lib";
const [world, out, ...routes] = process.argv.slice(2);
await up(world);
const b = await launch();
for (const spec of routes) {
  const [route, size, scheme] = spec.split("@");
  const [w, h] = (size || "1440x900").split("x").map(Number);
  const page = await open(b, { w, h, scale: 1, scheme: (scheme as any) || "dark", route, phone: w < 600 });
  const name = `${out}/${route.replace(/[#/]+/g, "_").replace(/^_|_$/g, "") || "home"}-${w}${scheme ? "-" + scheme : ""}.png`;
  await page.screenshot({ path: name });
  console.log(name);
  await page.context().close();
}
await b.close();
down();
process.exit(0);
