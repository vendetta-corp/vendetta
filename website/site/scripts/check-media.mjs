// Exits non-zero while a page asks for media that has no manifest or no file. Run after a build.
import fs from "node:fs";

const file = ".media-report.json";
const missing = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")).missing : {};
const byPage = {};
for (const [slug, { pages }] of Object.entries(missing)) {
  for (const page of pages) (byPage[page] ??= []).push(slug);
}
const pages = Object.keys(byPage).sort();
if (!pages.length) {
  console.log("media: nothing missing");
  process.exit(0);
}
console.log(`Missing media: ${Object.keys(missing).length} slugs on ${pages.length} pages\n`);
for (const page of pages) console.log(`${page}\n  ${byPage[page].sort().join(" ")}\n`);
process.exit(1);
