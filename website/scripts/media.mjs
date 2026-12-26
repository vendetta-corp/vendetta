#!/usr/bin/env node
// Media files live in the R2 bucket vendetta-media, never in git. media.lock.json maps
// each file's path (from website/) to its SHA-256; the bucket keeps it at sha256/HASH.EXT.
//
//   node scripts/media.mjs pull [PREFIX...]   download what is missing or changed
//   node scripts/media.mjs push [--prune]     upload new and changed media, update the lock
//   node scripts/media.mjs check [--remote]   the lock matches the files here (and the bucket)
//
// Media is any file with a video, audio, or archive extension, or over its size limit in
// tests/fixtures/file_limits.mjs (500 KiB; generated files have their own).
// push needs `wrangler login`; --prune drops lock entries whose files are gone.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { limit, MEDIA_EXT } from "../../tests/fixtures/file_limits.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const lockFile = path.join(root, "media.lock.json");
const ignoreFile = path.join(root, ".gitignore");
const SKIP = new Set(["node_modules", "dist", ".astro", ".wrangler", "out", "shots", ".git"]);
const SKIP_PATHS = new Set(["site/public/m", "media/films/public"]); // WebP copies the build makes; what the films stage to render
const BUCKET = "vendetta-media";
const ACCOUNT = "263cc969cab9502c13d0b787b23829d2";
const BEGIN = "# media.mjs: large files without a media extension, kept in R2";
const END = "# media.mjs end";

const readLock = () => JSON.parse(fs.readFileSync(lockFile, "utf8"));
const writeLock = (lock) => {
  lock.files = Object.fromEntries(Object.entries(lock.files).sort(([a], [b]) => a.localeCompare(b)));
  fs.writeFileSync(lockFile, JSON.stringify(lock, null, 1) + "\n");
};
const sha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const key = (rel, hash) => `sha256/${hash}${path.extname(rel).toLowerCase()}`;
const isMedia = (rel, size) => MEDIA_EXT.test(rel) || size > limit(`website/${rel}`);

function* walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    const rel = path.relative(root, full);
    if (entry.isDirectory()) {
      if (!SKIP.has(entry.name) && !SKIP_PATHS.has(rel)) yield* walk(full);
    } else if (entry.isFile() && !entry.name.includes(".part-")) {
      yield rel;
    }
  }
}

async function pool(items, n, fn) {
  const queue = [...items];
  await Promise.all(Array.from({ length: n }, async () => {
    while (queue.length) await fn(queue.shift());
  }));
}

async function pull(prefixes) {
  const lock = readLock();
  const want = Object.entries(lock.files).filter(([rel]) => !prefixes.length || prefixes.some((p) => rel.startsWith(p)));
  const base = process.env.MEDIA_URL ?? lock.base;
  let fetched = 0;
  const failed = [];
  await pool(want, 8, async ([rel, { sha256: hash, size }]) => {
    const file = path.join(root, rel);
    if (fs.existsSync(file) && fs.statSync(file).size === size && sha256(file) === hash) return;
    const url = `${base}/${key(rel, hash)}`;
    for (let attempt = 1; ; attempt++) {
      try {
        const res = await fetch(url);
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const body = Buffer.from(await res.arrayBuffer());
        if (createHash("sha256").update(body).digest("hex") !== hash) throw new Error("hash differs from the lock");
        fs.mkdirSync(path.dirname(file), { recursive: true });
        const part = `${file}.part-${process.pid}`;
        fs.writeFileSync(part, body);
        fs.renameSync(part, file);
        fetched++;
        return;
      } catch (err) {
        if (attempt < 3) continue;
        failed.push(`${rel}: ${err.message} (${url})`);
        return;
      }
    }
  });
  console.log(`media: ${want.length} files, ${fetched} downloaded`);
  if (failed.length) {
    console.error(failed.join("\n"));
    process.exit(1);
  }
}

function wrangler(args) {
  const bin = path.join(root, "site/node_modules/.bin/wrangler");
  if (!fs.existsSync(bin)) throw new Error("run bun install in site/ first: push uses its wrangler");
  execFileSync(bin, args, {
    stdio: ["ignore", "ignore", "inherit"],
    env: { ...process.env, CLOUDFLARE_ACCOUNT_ID: process.env.CLOUDFLARE_ACCOUNT_ID ?? ACCOUNT },
  });
}

const contentType = (rel) =>
  ({ ".mp4": "video/mp4", ".m4v": "video/mp4", ".mov": "video/quicktime", ".webm": "video/webm", ".mp3": "audio/mpeg",
    ".m4a": "audio/mp4", ".wav": "audio/wav", ".ogg": "audio/ogg", ".opus": "audio/ogg", ".png": "image/png",
    ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".webp": "image/webp" })[path.extname(rel).toLowerCase()] ??
  "application/octet-stream";

function push(prune) {
  const lock = readLock();
  const found = new Set();
  let uploaded = 0;
  for (const rel of walk(root)) {
    const size = fs.statSync(path.join(root, rel)).size;
    if (!isMedia(rel, size)) continue;
    found.add(rel);
    const hash = sha256(path.join(root, rel));
    if (lock.files[rel]?.sha256 === hash) continue;
    wrangler(["r2", "object", "put", `${BUCKET}/${key(rel, hash)}`, "--remote", "--file", path.join(root, rel),
      "--content-type", contentType(rel), "--cache-control", "public, max-age=31536000, immutable"]);
    lock.files[rel] = { sha256: hash, size };
    uploaded++;
    console.log(`media: uploaded ${rel}`);
  }
  const gone = Object.keys(lock.files).filter((rel) => !found.has(rel));
  if (gone.length && !prune) {
    console.error(`media: in the lock but not here (run pull, or push --prune to drop them):\n  ${gone.join("\n  ")}`);
    process.exit(1);
  }
  for (const rel of gone) delete lock.files[rel];
  writeLock(lock);
  writeIgnores(lock);
  console.log(`media: ${uploaded} uploaded, ${gone.length} dropped, ${Object.keys(lock.files).length} in the lock`);
}

/** Lists in website/.gitignore the locked files no extension pattern there already ignores. */
function writeIgnores(lock) {
  const text = fs.readFileSync(ignoreFile, "utf8");
  const start = text.indexOf(BEGIN);
  const stop = text.indexOf(END);
  if (start < 0 || stop < start) throw new Error(`${ignoreFile} lost its "${BEGIN}" section`);
  const extra = Object.keys(lock.files).filter((rel) => !MEDIA_EXT.test(rel)).map((rel) => `/${rel}`);
  fs.writeFileSync(ignoreFile, `${text.slice(0, start)}${BEGIN}\n${extra.map((l) => l + "\n").join("")}${text.slice(stop)}`);
}

async function check(remote) {
  const lock = readLock();
  const problems = [];
  const tracked = execFileSync("git", ["ls-files", "-z", "--", "."], { cwd: root, encoding: "utf8" }).split("\0").filter(Boolean);
  for (const rel of tracked) {
    const file = path.join(root, rel);
    if (!fs.existsSync(file)) continue;
    if (isMedia(rel, fs.statSync(file).size)) problems.push(`${rel}: media in git; run push and git rm --cached it`);
  }
  for (const [rel, { sha256: hash, size }] of Object.entries(lock.files)) {
    const file = path.join(root, rel);
    if (fs.existsSync(file) && (fs.statSync(file).size !== size || sha256(file) !== hash)) {
      problems.push(`${rel}: changed since the lock; run push`);
    }
    try {
      execFileSync("git", ["check-ignore", "-q", "--no-index", rel], { cwd: root });
    } catch {
      problems.push(`${rel}: not ignored by git; run push`);
    }
  }
  if (remote) {
    await pool(Object.entries(lock.files), 8, async ([rel, { sha256: hash, size }]) => {
      const res = await fetch(`${lock.base}/${key(rel, hash)}`, { method: "HEAD" });
      if (!res.ok || Number(res.headers.get("content-length")) !== size) problems.push(`${rel}: not in the bucket (HTTP ${res.status})`);
    });
  }
  if (problems.length) {
    console.error(problems.sort().join("\n"));
    process.exit(1);
  }
  console.log(`media: ${Object.keys(lock.files).length} files in the lock${remote ? ", all in the bucket" : ""}`);
}

const [command, ...rest] = process.argv.slice(2);
if (command === "pull") await pull(rest);
else if (command === "push") push(rest.includes("--prune"));
else if (command === "check") await check(rest.includes("--remote"));
else {
  console.error("usage: media.mjs pull [PREFIX...] | push [--prune] | check [--remote]");
  process.exit(2);
}
