// Renders the films: bun render.ts [slug ...]   (all of them without arguments)
// --prepare only stages the captures and fonts for `remotion studio`; --draft renders half size into out/ and publishes nothing.
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { loadavg } from "node:os";
import { join, resolve } from "node:path";
import { FPS, captions, filmSeconds } from "./src/shots";

const HERE = import.meta.dir;
const SITE = resolve(HERE, "../..");
const MEDIA = join(SITE, "site/public/media");
const MANIFEST = join(SITE, "media/manifest");
const PUBLIC = join(HERE, "public");
const OUT = join(HERE, "out");
const LOAD_LIMIT = Number(process.env.FILMS_MAX_LOAD ?? 24);

/** Copies a file when the copy is missing or older. */
function stage(from: string, to: string) {
  if (existsSync(to) && statSync(to).mtimeMs >= statSync(from).mtimeMs && statSync(to).size === statSync(from).size) return;
  copyFileSync(from, to);
}

/** The captures (never the films themselves) and the fonts, where Remotion serves them, and what the films know of each. */
function prepare() {
  mkdirSync(join(PUBLIC, "media"), { recursive: true });
  mkdirSync(join(PUBLIC, "fonts"), { recursive: true });
  mkdirSync(OUT, { recursive: true });
  for (const font of readdirSync(join(SITE, "shared/fonts"))) stage(join(SITE, "shared/fonts", font), join(PUBLIC, "fonts", font));
  const sources: Record<string, unknown> = {};
  for (const name of readdirSync(MANIFEST)) {
    const m = JSON.parse(readFileSync(join(MANIFEST, name), "utf8"));
    if (m.kind === "film") continue;
    const file = String(m.src).replace(/^\/media\//, "");
    stage(join(MEDIA, file), join(PUBLIC, "media", file));
    // A terminal capture's own margin colour, so the drawn window continues it.
    const edge = m.surface === "terminal" ? "#" + execFileSync("ffmpeg", ["-v", "error", "-i", join(MEDIA, file), "-frames:v", "1", "-vf", "crop=2:2:2:2,scale=1:1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).toString("hex") : undefined;
    sources[m.slug] = { edge, slug: m.slug, kind: m.kind, surface: m.surface, file: `media/${file}`, width: m.width, height: m.height, seconds: m.seconds, marks: m.marks };
  }
  writeFileSync(join(HERE, "src/sources.json"), JSON.stringify(sources, null, 1) + "\n");
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
/** Other work on this computer goes first. */
async function quiet() {
  while (loadavg()[0] > LOAD_LIMIT) {
    console.log(`load ${loadavg()[0].toFixed(1)}, waiting`);
    await sleep(30_000);
  }
}

const stamp = (seconds: number) => {
  const ms = Math.round(seconds * 1000);
  const p = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${p(Math.floor(ms / 3_600_000))}:${p(Math.floor(ms / 60_000) % 60)}:${p(Math.floor(ms / 1000) % 60)},${p(ms % 1000, 3)}`;
};

async function render(id: string) {
  const { films } = await import("./src/films");
  const film = films[id];
  if (!film) throw new Error(`no film ${id}; there are ${Object.keys(films).join(", ")}`);
  await quiet();
  const nice = ["-n", "15"];
  if (process.argv.includes("--draft")) {
    // A half-size look before the real render; nothing is published.
    execFileSync("nice", [...nice, "bunx", "remotion", "render", "src/index.ts", id, join(OUT, `${id}.draft.mp4`), "--concurrency", process.env.FILMS_CONCURRENCY ?? "2", "--scale", "0.5", "--image-format", "jpeg", "--crf", "22", "--log", "error", "--public-dir", PUBLIC], { cwd: HERE, stdio: "inherit" });
    return;
  }
  const master = join(OUT, `${id}.master.mp4`);
  execFileSync("nice", [...nice, "bunx", "remotion", "render", "src/index.ts", id, master, "--concurrency", process.env.FILMS_CONCURRENCY ?? "2", "--crf", "8", "--codec", "h264", "--pixel-format", "yuv420p", "--log", "error", "--public-dir", PUBLIC], { cwd: HERE, stdio: "inherit" });
  const mp4 = join(MEDIA, `${id}.mp4`);
  for (const crf of [20, 22, 24, 26, 28, 30, 32]) {
    execFileSync("nice", [...nice, "ffmpeg", "-y", "-v", "error", "-i", master, "-c:v", "libx264", "-preset", "slow", "-crf", String(crf), "-tune", "animation", "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-an", mp4]);
    if (statSync(mp4).size <= film.maxBytes) break;
  }
  if (statSync(mp4).size > film.maxBytes) throw new Error(`${id}: ${statSync(mp4).size} bytes, over ${film.maxBytes}`);
  execFileSync("ffmpeg", ["-y", "-v", "error", "-ss", String(film.posterAt), "-i", master, "-frames:v", "1", "-q:v", "3", join(MEDIA, `${id}.jpg`)]);
  const seconds = filmSeconds(film.shots);
  const lines = captions(film.shots);
  if (lines.length) writeFileSync(join(MEDIA, `${id}.onscreen.srt`), lines.map((c, i) => `${i + 1}\n${stamp(c.from)} --> ${stamp(c.to)}\n${c.text}\n`).join("\n"));
  // `phone`, the take a phone shows instead, is set by hand in the manifest and kept.
  const file = join(MANIFEST, `${id}.json`);
  const phone = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")).phone : undefined;
  writeFileSync(
    file,
    JSON.stringify({ slug: id, kind: "film", surface: "film", src: `/media/${id}.mp4`, poster: `/media/${id}.jpg`, width: film.width, height: film.height, seconds: Math.round(seconds * 10) / 10, alt: film.alt, frame: "none", ...(lines.length ? { captions: `/media/${id}.onscreen.srt` } : {}), ...(phone ? { phone } : {}) }, null, 2) + "\n",
  );
  console.log(`${id}: ${seconds.toFixed(1)}s, ${(statSync(mp4).size / 1e6).toFixed(2)} MB, ${Math.round(seconds * FPS)} frames`);
}

prepare();
if (!process.argv.includes("--prepare")) {
  const wanted = process.argv.slice(2).filter((a) => !a.startsWith("--"));
  const { films } = await import("./src/films");
  for (const id of wanted.length ? wanted : Object.keys(films)) await render(id);
}
