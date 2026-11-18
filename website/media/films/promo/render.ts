// Renders the promo: cd media/films && bun promo/render.ts
//   --prepare   only stage fonts, captures, textures, and audio under public/ (for stills and the studio)
//   --draft     half size into out/, nothing published
// Two masters from one timeline: with the music bed, and without it but with the sounds.
import { copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";
import { BEAT_INT, FPS, H, SHOTS, SHOT_BEATS, TEXT, TOTAL, W, beatT } from "./src/timeline";
import { CAPTURES, STILLS } from "./src/lib/Devices";

const HERE = import.meta.dir;
const FILMS = resolve(HERE, "..");
const SITE = resolve(HERE, "../../..");
const MEDIA = join(SITE, "site/public/media");
const PUBLIC = join(FILMS, "public");
const OUT = join(FILMS, "out");
const ENTRY = "promo/src/index.ts";
const MAX_BYTES = 24_000_000;
const ALT = "Vendetta in a minute: agents keep running in the terminals they were started in, one asks a question and it is answered from a phone, cards of agents from different harnesses are dealt onto one overview, and the apps show a voice note, a reply read aloud, a box on a video frame, a diff, a page, a schedule, and a timer";

function stage(from: string, to: string) {
  if (existsSync(to) && statSync(to).mtimeMs >= statSync(from).mtimeMs && statSync(to).size === statSync(from).size) return;
  copyFileSync(from, to);
}
function prepare() {
  for (const dir of ["media", "fonts", "promo/textures", "promo/audio/sfx"]) mkdirSync(join(PUBLIC, dir), { recursive: true });
  mkdirSync(OUT, { recursive: true });
  for (const font of readdirSync(join(SITE, "shared/fonts"))) stage(join(SITE, "shared/fonts", font), join(PUBLIC, "fonts", font));
  for (const c of [...Object.values(CAPTURES), ...Object.values(STILLS)]) stage(join(MEDIA, c.file.replace(/^media\//, "")), join(PUBLIC, c.file));
  cpSync(join(HERE, "assets/textures"), join(PUBLIC, "promo/textures"), { recursive: true });
  const sfx = join(HERE, "audio/sfx");
  if (existsSync(sfx)) for (const f of readdirSync(sfx)) if (/\.(mp3|wav)$/.test(f)) stage(join(sfx, f), join(PUBLIC, "promo/audio/sfx", f));
  if (!existsSync(join(PUBLIC, "promo/audio/bgm.wav"))) execFileSync("sh", [join(HERE, "audio/build-bgm.sh"), join(PUBLIC, "promo/audio")], { stdio: "inherit" });
}

const stamp = (seconds: number) => {
  const ms = Math.max(0, Math.round(seconds * 1000));
  const p = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${p(Math.floor(ms / 3_600_000))}:${p(Math.floor(ms / 60_000) % 60)}:${p(Math.floor(ms / 1000) % 60)},${p(ms % 1000, 3)}`;
};
const remotion = (args: string[]) => execFileSync("nice", ["-n", "15", "bunx", "remotion", ...args, "--concurrency", process.env.FILMS_CONCURRENCY ?? "1", "--log", "error", "--public-dir", PUBLIC], { cwd: FILMS, stdio: "inherit" });

function render() {
  const takes: [string, object][] = [["promo", { bgm: true, sfx: true }], ["promo-nomusic", { bgm: false, sfx: true }]];
  for (const [name, props] of takes) {
    const propsFile = join(OUT, `${name}.props.json`);
    writeFileSync(propsFile, JSON.stringify(props));
    if (process.argv.includes("--draft")) {
      remotion(["render", ENTRY, "Promo", join(OUT, `${name}.draft.mp4`), "--scale", "0.5", "--image-format", "jpeg", "--crf", "22", `--props=${propsFile}`]);
      continue;
    }
    const master = join(OUT, `${name}.master.mp4`);
    remotion(["render", ENTRY, "Promo", master, "--crf", "8", "--codec", "h264", "--pixel-format", "yuv420p", "--audio-codec", "aac", "--audio-bitrate", "320k", `--props=${propsFile}`]);
    const mp4 = join(MEDIA, `${name}.mp4`);
    for (const crf of [19, 21, 23, 25, 27, 29]) {
      execFileSync("nice", ["-n", "15", "ffmpeg", "-y", "-v", "error", "-i", master, "-c:v", "libx264", "-preset", "slow", "-crf", String(crf), "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", mp4]);
      if (statSync(mp4).size <= MAX_BYTES) break;
    }
    if (statSync(mp4).size > MAX_BYTES) throw new Error(`${name}: ${statSync(mp4).size} bytes`);
    console.log(`${name}: ${(TOTAL / FPS).toFixed(1)} s, ${(statSync(mp4).size / 1e6).toFixed(2)} MB`);
  }
  if (process.argv.includes("--draft")) return;
  execFileSync("ffmpeg", ["-y", "-v", "error", "-ss", String(beatT(128)), "-i", join(OUT, "promo.master.mp4"), "-frames:v", "1", "-q:v", "3", join(MEDIA, "promo.jpg")]);
  const cues = Object.values(TEXT).map((t) => ({ from: beatT(t.beats[0]), to: Math.min(TOTAL / FPS, beatT(t.beats[1])), text: t.text })).sort((a, b) => a.from - b.from);
  writeFileSync(join(MEDIA, "promo.onscreen.srt"), cues.map((c, i) => `${i + 1}\n${stamp(c.from)} --> ${stamp(c.to)}\n${c.text}\n`).join("\n"));
  writeFileSync(
    join(SITE, "media/manifest/promo.json"),
    JSON.stringify({ slug: "promo", kind: "film", surface: "film", src: "/media/promo.mp4", poster: "/media/promo.jpg", width: W, height: H, seconds: Math.round((TOTAL / FPS) * 10) / 10, alt: ALT, frame: "none", captions: "/media/promo.onscreen.srt", noMusic: "/media/promo-nomusic.mp4" }, null, 2) + "\n",
  );
}

/** What sync.py checks a render against: the grid, the cuts and beat-pinned actions, and where the sharp sounds were placed. */
async function plan() {
  const { SFX_PLACED, BEAT_ACTIONS } = await import("./src/sound");
  const cuts = [
    ...(Object.keys(SHOTS) as (keyof typeof SHOTS)[]).slice(1).map((name) => ({ what: `cut to ${name}`, frame: SHOTS[name].from, beat: SHOT_BEATS[name][0] })),
    ...BEAT_ACTIONS,
  ];
  const sharp = ["fs-623624.mp3", "fs-671375.mp3", "fs-571577.mp3", "fs-653910.mp3"];
  const probes = SFX_PLACED.filter((x) => sharp.includes(x.file)).filter((x, i, all) => all.findIndex((y) => y.file === x.file) === i || x.file === "fs-571577.mp3").slice(0, 8).map((x) => ({ what: x.what, file: `promo/audio/sfx/${x.file}`, from_frame: x.from }));
  writeFileSync(join(OUT, "promo.plan.json"), JSON.stringify({ fps: FPS, beat: BEAT_INT, beat0: beatT(0), bed: "promo/audio/bgm.wav", cuts, probes }, null, 1));
}

prepare();
if (process.argv.includes("--plan")) await plan();
else if (!process.argv.includes("--prepare")) render();
