// Frames of one composition in a single pass, and a contact sheet of them:
//   cd media/films && nice -n 15 node promo/qa.mjs shot-hero 0,30,60,90 [scale=0.5]
//   frames may be a list (0,30,60) or a range with a step (0-220:10). Output: out/qa/COMP/fNNNN.jpg and sheet.jpg
import { bundle } from "@remotion/bundler";
import { openBrowser, renderStill, selectComposition } from "@remotion/renderer";
import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const films = resolve(here, "..");
const [id, spec, scaleArg] = process.argv.slice(2);
const scale = Number(scaleArg ?? 0.5);
const frames = spec.includes("-")
  ? (() => {
      const [range, step] = spec.split(":");
      const [a, b] = range.split("-").map(Number);
      const out = [];
      for (let f = a; f <= b; f += Number(step ?? 10)) out.push(f);
      return out;
    })()
  : spec.split(",").map(Number);
const dir = join(films, "out/qa", id);
mkdirSync(dir, { recursive: true });
const serveUrl = await bundle({ entryPoint: join(here, "src/index.ts"), publicDir: join(films, "public"), onProgress: () => {} });
const composition = await selectComposition({ serveUrl, id, inputProps: {}, chromiumOptions: { gl: "swangle" } });
const browser = await openBrowser("chrome", { chromiumOptions: { gl: "swangle" } });
const files = [];
for (const frame of frames) {
  if (frame >= composition.durationInFrames) continue;
  const output = join(dir, `f${String(frame).padStart(4, "0")}${scale === 1 ? "-full" : ""}.jpg`);
  await renderStill({ composition, serveUrl, output, frame, scale, imageFormat: "jpeg", jpegQuality: 88, inputProps: {}, puppeteerInstance: browser, chromiumOptions: { gl: "swangle" } });
  files.push(output);
}
await browser.close({ silent: true });
if (files.length > 1 && scale < 1) {
  const cols = Math.min(4, files.length);
  const rows = Math.ceil(files.length / cols);
  const inputs = files.flatMap((f) => ["-i", f]);
  execFileSync("ffmpeg", ["-v", "error", "-y", ...inputs, "-filter_complex", `${files.map((_, i) => `[${i}]scale=480:-1[s${i}]`).join(";")};${files.map((_, i) => `[s${i}]`).join("")}xstack=inputs=${files.length}:layout=${files.map((_, i) => `${(i % cols) * 480}_${Math.floor(i / cols) * 270}`).join("|")}:fill=black`, "-frames:v", "1", "-q:v", "3", join(dir, "sheet.jpg")]);
  console.log(join(dir, "sheet.jpg"));
}
console.log(files.length, "frames in", dir, "rows", Math.ceil(files.length / 4));
process.exit(0);
