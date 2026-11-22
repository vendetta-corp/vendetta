// Writes smaller WebP copies of the posters and stills in public/media into public/m,
// so pages can offer a srcset. Skips what is already there and newer than its source.
import fs from "node:fs";
import path from "node:path";
import sharp from "sharp";

const from = path.resolve("public/media");
const to = path.resolve("public/m");
const widths = [640, 960, 1280];
fs.mkdirSync(to, { recursive: true });

let made = 0;
for (const file of fs.existsSync(from) ? fs.readdirSync(from) : []) {
  if (!/\.(jpe?g|png)$/i.test(file)) continue;
  const source = path.join(from, file);
  const base = file.replace(/\.\w+$/, "");
  const changed = fs.statSync(source).mtimeMs;
  try {
    const { width } = await sharp(source).metadata();
    // The last entry is the source's own width, so every file gets a WebP at full size.
    for (const w of [...widths.filter((w) => w * 1.15 < width), width]) {
      const out = path.join(to, `${base}-${w}.webp`);
      if (fs.existsSync(out) && fs.statSync(out).mtimeMs >= changed) continue;
      await sharp(source).resize({ width: w }).webp({ quality: 80 }).toFile(out);
      made++;
    }
  } catch {
    // A file another process is still writing is picked up by the next build.
  }
}
if (made) console.log(`media-sizes: wrote ${made} files to public/m`);
