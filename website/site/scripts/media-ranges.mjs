// Writes functions/media/sizes.json: the byte size of each built video, which
// functions/media/[[path]].ts needs to answer range requests (the static file it
// reads carries no Content-Length).
import { readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const dir = new URL("../dist/media/", import.meta.url).pathname;
const sizes = {};
for (const name of readdirSync(dir).sort()) {
  if (name.endsWith(".mp4")) sizes[name] = statSync(join(dir, name)).size;
}
writeFileSync(new URL("../functions/media/sizes.json", import.meta.url), JSON.stringify(sizes, null, 1) + "\n");
console.log(`media-ranges: sizes of ${Object.keys(sizes).length} videos written`);
