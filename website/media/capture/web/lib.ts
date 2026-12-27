// Shared by the web capture scripts: the servers (the product's mock with one of
// media/worlds, and its dev server), a paired page, a visible pointer, stepped time
// for frame-exact clips, encoding, manifests, and the leak check.
import { createRequire } from "node:module";
import { mkdirSync, rmSync, writeFileSync, existsSync, statSync, readFileSync, readlinkSync } from "node:fs";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { connect } from "node:net";
import { join, resolve } from "node:path";
import { shifted } from "./daytime";

export const WEB = process.env.VENDETTA_WEB ?? resolve(import.meta.dir, "../../../../web");
const MOCK_PORT = Number(process.env.MEDIA_MOCK_PORT ?? 8851);
const WEB_PORT = Number(process.env.MEDIA_WEB_PORT ?? 5251);
/** The address the client shows in Settings; Chrome maps it to the dev server. */
export const HOST = "workstation.example.ts.net:8743";
export const BASE = `http://${HOST}/`;
export const MOCK = `http://127.0.0.1:${MOCK_PORT}`;
export const SITE = resolve(import.meta.dir, "../../..");
export const PUBLIC = join(SITE, "site/public/media");
export const MANIFEST = join(SITE, "media/manifest");
export const WORLDS = join(SITE, "media/worlds");
export const WORK = process.env.MEDIA_WORK ?? join(SITE, "media/out/web");
/** Where drafts go: each still once at 1x, each clip as its contact sheet; nothing is published. */
export const DRAFT = process.env.DRAFT;
if (DRAFT) mkdirSync(DRAFT, { recursive: true });
const require = createRequire(`${WEB}/package.json`);
const { chromium } = require("@playwright/test");

export type Page = any;
export const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/**
 * The worlds tell of a working day, so the captures show an afternoon whenever they are taken: from
 * 18:00 to 10:00 the mock's clock and the page's run from 15:10 of the day.
 */
const SHIFT = (() => {
  const [h, m] = new Date().toLocaleTimeString("en-GB", { timeZone: "Europe/Berlin" }).split(":").map(Number);
  return h >= 10 && h < 18 ? 0 : (15 * 60 + 10 - (h * 60 + m)) * 60_000;
})();

// MARK: Servers

const children: ChildProcess[] = [];
let mock: ChildProcess | undefined;
const listening = (port: number) =>
  new Promise<boolean>((done) => {
    const s = connect(port, "127.0.0.1");
    s.once("connect", () => (s.destroy(), done(true)));
    s.once("error", () => {
      const s6 = connect(port, "::1");
      s6.once("connect", () => (s6.destroy(), done(true)));
      s6.once("error", () => done(false));
    });
  });
async function until(port: number, open: boolean) {
  for (let i = 0; i < 100; i++) {
    if ((await listening(port)) === open) return;
    await sleep(100);
  }
  throw new Error(`port ${port} did not ${open ? "open" : "close"}`);
}
const nice = (cmd: string, args: string[], env: Record<string, string>) => {
  const child = spawn("nice", ["-n", "15", cmd, ...args], { cwd: WEB, env: { ...process.env, ...env }, stdio: ["ignore", "ignore", cmd === "bun" ? "inherit" : "ignore"] });
  children.push(child);
  return child;
};
const stopAll = () => {
  for (const c of children) if (c.exitCode === null) c.kill("SIGTERM");
};
process.on("exit", stopAll);
process.on("SIGINT", () => process.exit(130));
process.on("SIGTERM", () => process.exit(143));

/** Starts the mock on a world (a file in media/worlds), fresh each time, and the dev server once. */
export async function up(world: string, env: Record<string, string> = {}) {
  if (mock) {
    mock.kill("SIGTERM");
    await until(MOCK_PORT, false);
  } else if (await listening(MOCK_PORT)) {
    // A mock an earlier run of these scripts left behind is stopped; anyone else's is left alone.
    const pid = /pid=(\d+)/.exec(execFileSync("ss", ["-ltnpH", `sport = :${MOCK_PORT}`]).toString())?.[1];
    const ours = pid && readlinkSync(`/proc/${pid}/cwd`) === WEB && readFileSync(`/proc/${pid}/environ`, "utf8").includes("MOCK_WORLD=");
    if (!ours) throw new Error(`port ${MOCK_PORT} is taken; set MEDIA_MOCK_PORT`);
    process.kill(Number(pid), "SIGTERM");
    await until(MOCK_PORT, false);
  }
  mock = nice("bun", ["--preload", join(import.meta.dir, "daytime.ts"), "mock/server.ts", "--port", String(MOCK_PORT)], { TZ: "Europe/Berlin", CAPTURE_SHIFT: String(SHIFT), MOCK_DEMO: "1", MOCK_QUIET: "1", MOCK_WORLD: join(WORLDS, `${world}.ts`), ...env });
  await until(MOCK_PORT, true);
  if (!(await listening(WEB_PORT))) {
    nice("bunx", ["vite", "--port", String(WEB_PORT), "--strictPort"], { VENDETTA_APP: `ws://127.0.0.1:${MOCK_PORT}`, __VITE_ADDITIONAL_SERVER_ALLOWED_HOSTS: HOST.split(":")[0] });
    await until(WEB_PORT, true);
    cold = true;
  }
}
/** The dev server has just started: its first page comes before the modules it still has to build. */
let cold = false;
export function down() {
  stopAll();
}

/** A beat of the world (media/worlds): POST /beat/NAME. */
export async function beat(name: string, params: Record<string, string | number> = {}, body?: string): Promise<any> {
  const query = new URLSearchParams(Object.entries(params).map(([k, v]) => [k, String(v)]));
  const r = await fetch(`${MOCK}/beat/${name}?${query}`, { method: "POST", body });
  if (!r.ok) throw new Error(`beat ${name}: ${r.status} ${await r.text()}`);
  return r.json();
}
/** A test hook of the mock: GET path. */
export const hook = async (path: string) => (await fetch(MOCK + path)).text();

// MARK: Pages

export const launch = () =>
  chromium.launch({
    executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable",
    args: [
      `--host-resolver-rules=MAP ${HOST} [::1]:${WEB_PORT}`,
      `--unsafely-treat-insecure-origin-as-secure=http://${HOST}`,
      "--use-fake-device-for-media-stream",
      "--use-fake-ui-for-media-stream",
      "--autoplay-policy=no-user-gesture-required",
      "--hide-scrollbars",
      "--force-color-profile=srgb",
      // A page in a chat is another site: in a process of its own its text would be drawn at 1x and stretched.
      "--disable-site-isolation-trials",
    ],
  });

export interface OpenOptions {
  w?: number;
  h?: number;
  scale?: number;
  scheme?: "dark" | "light";
  route?: string;
  prefs?: Record<string, string>;
  /** A phone: touch, no hover. */
  phone?: boolean;
  /** Stepped time, for clips. */
  clock?: boolean;
  /** The part of the viewport that is published, in CSS pixels. */
  crop?: { x: number; y: number; w: number; h: number };
  /** Before a still's second theme, when the first take changed the world. */
  fresh?: () => Promise<void>;
}
const clipOf = (o: OpenOptions) => (o.crop ? { clip: { x: o.crop.x, y: o.crop.y, width: o.crop.w, height: o.crop.h } } : {});
/** The full window, for /press and the docs: published as SLUG-full. */
export const FULL: OpenOptions = { w: 1440, h: 900, scale: 1.5 };
/**
 * Focused views, whose text reads at the width the site shows them: the window without its rail and
 * list (`main`), or a small window. The rail and list are 364 px wide up to a 1376 px window; from
 * 1280 px a chat has its details beside it.
 */
export const main = (h: number): OpenOptions => ({ w: 1279, h, scale: 2, crop: { x: 356, y: 0, w: 923, h } });
export const MAIN = main(640);
export const SMALL: OpenOptions = { w: 920, h: 660, scale: 2 };
/** A chat with its details beside it, without the rail and list. */
export const PANEL: OpenOptions = { w: 1440, h: 760, scale: 2, crop: { x: 370, y: 0, w: 1070, h: 760 } };
/** The overview without the rail and list, wide enough for its four lanes. */
export const lanes = (h: number): OpenOptions => ({ ...PANEL, h, crop: { ...PANEL.crop!, h } });
export const LANES = lanes(640);
export const DESKTOP = { w: 1440, h: 900, scale: 2 };
export const PHONE = { w: 390, h: 844, scale: 3, phone: true };

/** A paired page on the mock in Advanced, at a route, with fonts loaded. */
export async function open(browser: any, o: OpenOptions = {}): Promise<Page> {
  const ctx = await browser.newContext({
    viewport: { width: o.w ?? 1440, height: o.h ?? 900 },
    deviceScaleFactor: DRAFT ? 1 : o.scale ?? 2,
    colorScheme: o.scheme ?? "dark",
    hasTouch: o.phone ?? false,
    locale: "en-GB",
    timezoneId: "Europe/Berlin",
    permissions: ["microphone", "notifications", "clipboard-read", "clipboard-write"],
  });
  if (SHIFT && !o.clock) await ctx.addInitScript(`(${shifted})(${SHIFT})`);
  const page = await ctx.newPage();
  if (cold) {
    cold = false;
    await page.goto(BASE, { waitUntil: "networkidle" });
  }
  page.setDefaultTimeout(DRAFT ? 10_000 : 30_000);
  page.on("pageerror", (e: Error) => console.error("pageerror", e.message));
  await page.goto(BASE);
  await page.evaluate((prefs: Record<string, string>) => {
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }]));
    for (const [k, v] of Object.entries({ simple: "false", ...prefs })) localStorage.setItem(`vendetta.${k}`, v);
  }, o.prefs ?? {});
  if (o.clock) await page.clock.install({ time: Date.now() + SHIFT });
  await page.goto(BASE + (o.route ?? "#/"));
  await page.reload();
  await page.evaluate(() => (document as any).fonts.ready);
  await settled(page);
  await page.waitForTimeout(1200);
  return page;
}
/** Until nothing is still on its way: no placeholder rows, every picture and harness logo here, for half a second. */
export async function settled(page: Page) {
  let calm = 0;
  for (let i = 0; i < 150 && calm < 5; i++) {
    const waits = await page.evaluate(() => !!document.querySelector(".skeletons, .boot, .provider-icon:not([data-provider]):not(:has(svg))") || !document.querySelector(".shell, main, form") || [...document.images].some((img) => !img.complete));
    calm = waits ? 0 : calm + 1;
    await sleep(100);
  }
}

// MARK: Stills

export interface Meta {
  alt: string;
  frame: "browser" | "phone" | "terminal" | "none";
  surface: "web" | "web-phone";
}
/** Writes a capture's manifest. Its `phone`, the take a phone shows instead, is set by hand and kept. */
const writeManifest = (slug: string, body: Record<string, unknown>) => {
  mkdirSync(MANIFEST, { recursive: true });
  const file = join(MANIFEST, `${slug}.json`);
  const phone = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")).phone : undefined;
  writeFileSync(file, JSON.stringify({ slug, ...body, ...(phone ? { phone } : {}) }, null, 2) + "\n");
};
const size = (file: string) => {
  const [width, height] = execFileSync("ffprobe", ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", file]).toString().trim().split(",").map(Number);
  return { width, height };
};

/** Collects every text a published frame showed, for the leak check. */
const seen: Record<string, string> = {};
export async function note(slug: string, page: Page) {
  const text: string = await page.evaluate(() => document.body.innerText + "\n" + [...document.querySelectorAll("iframe")].map((f) => { try { return (f as HTMLIFrameElement).contentDocument?.body.innerText ?? ""; } catch { return ""; } }).join("\n"));
  seen[slug] = (seen[slug] ?? "") + "\n" + text;
  mkdirSync(join(WORK, "text"), { recursive: true });
  writeFileSync(join(WORK, "text", `${slug}.txt`), seen[slug]);
}

/** A still in both themes: `shoot` gets a page per theme and leaves it as it should look. */
export async function still(browser: any, slug: string, meta: Meta, o: OpenOptions, arrange?: (page: Page) => Promise<void>, themes: ("dark" | "light")[] = ["dark", "light"]) {
  const out = DRAFT ?? PUBLIC;
  if (DRAFT) themes = themes.slice(0, 1);
  mkdirSync(out, { recursive: true });
  for (const scheme of themes) {
    if (scheme !== themes[0]) await o.fresh?.();
    const page = await open(browser, { ...o, scheme });
    try {
      if (arrange) await arrange(page);
      await settled(page);
    } catch (error) {
      if (DRAFT) await page.screenshot({ path: join(DRAFT, `${slug}-FAILED.png`), ...clipOf(o) });
      await page.context().close();
      throw error;
    }
    await page.waitForTimeout(400);
    const file = join(out, themes.length > 1 ? `${slug}-${scheme}.png` : `${slug}.png`);
    await page.screenshot({ path: file, ...clipOf(o) });
    await note(slug, page);
    await page.context().close();
  }
  if (DRAFT) return console.log("draft", slug);
  const first = themes.length > 1 ? `${slug}-dark.png` : `${slug}.png`;
  writeManifest(slug, {
    kind: "still", surface: meta.surface, src: `/media/${first}`, ...(themes.length > 1 ? { srcLight: `/media/${slug}-light.png` } : {}),
    ...size(join(PUBLIC, first)), alt: meta.alt, frame: meta.frame,
  });
  console.log("still", slug);
}

// MARK: Clips

const POINTER = `
(() => {
  if (document.getElementById("capture-pointer")) return;
  const touch = __TOUCH__;
  const style = document.createElement("style");
  style.textContent = \`
    #capture-pointer{position:fixed;left:0;top:0;z-index:2147483647;pointer-events:none;width:\${touch ? 34 : 22}px;height:\${touch ? 34 : 22}px;margin:\${touch ? -17 : -11}px 0 0 \${touch ? -17 : -11}px;border-radius:50%;
      background:rgba(150,150,150,.38);border:1.5px solid rgba(255,255,255,.9);box-shadow:0 0 0 1px rgba(0,0,0,.45),0 2px 8px rgba(0,0,0,.25);opacity:0;will-change:transform}
    #capture-pointer.shown{opacity:1}
    #capture-pointer.down{background:rgba(150,150,150,.7);scale:.82}
    #capture-pointer i{position:absolute;inset:-1.5px;border-radius:50%;border:1.5px solid rgba(160,160,160,.9);opacity:0}
    #capture-pointer.tap i{animation:capture-tap .45s ease-out}
    @keyframes capture-tap{from{opacity:.9;transform:scale(1)}to{opacity:0;transform:scale(2.4)}}
    \${touch ? "" : "*{cursor:none !important}"}\`;
  document.head.append(style);
  const dot = document.createElement("div");
  dot.id = "capture-pointer";
  dot.append(document.createElement("i"));
  document.documentElement.append(dot);
  window.__pointer = (x, y, state) => {
    dot.style.transform = \`translate(\${x}px,\${y}px)\`;
    if (state === "show") dot.classList.add("shown");
    if (state === "hide") dot.classList.remove("shown");
    if (state === "down") dot.classList.add("down");
    if (state === "up") { dot.classList.remove("down"); dot.classList.remove("tap"); void dot.offsetWidth; dot.classList.add("tap"); }
  };
})()`;

const ease = (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2);

export interface ClipOptions extends OpenOptions {
  fps?: number;
}
/** Sound plays in film time: it is silent here, and its position moves with the frames, not with the slower takes. */
function filmAudio() {
  const at = new WeakMap<HTMLAudioElement, number>();
  const playing = new Set<HTMLAudioElement>();
  const proto = HTMLAudioElement.prototype as any;
  proto.play = async function () { playing.add(this); this.dispatchEvent(new Event("play")); this.dispatchEvent(new Event("playing")); };
  proto.pause = function () { if (playing.delete(this)) this.dispatchEvent(new Event("pause")); };
  Object.defineProperty(proto, "paused", { get() { return !playing.has(this); } });
  Object.defineProperty(proto, "currentTime", { get() { return at.get(this) ?? 0; }, set(s: number) { at.set(this, s); } });
  (window as any).__audio = (dt: number) => {
    for (const audio of [...playing]) {
      const to = (at.get(audio) ?? 0) + dt * audio.playbackRate;
      const end = Number.isFinite(audio.duration) ? audio.duration : Infinity;
      at.set(audio, Math.min(to, end));
      audio.dispatchEvent(new Event("timeupdate"));
      if (to >= end) { playing.delete(audio); audio.dispatchEvent(new Event("ended")); }
    }
  };
}

/**
 * A clip recorded frame by frame: the page's clock is paused and stepped one frame
 * at a time, CSS animations and transitions with it, and each frame is a screenshot.
 */
export class Clip {
  frames: string[] = [];
  private n = 0;
  private x = 0;
  private y = 0;
  private cdp: any;
  private dir: string;
  readonly fps: number;
  private constructor(readonly page: Page, readonly slug: string, private o: ClipOptions) {
    this.fps = o.fps ?? (DRAFT ? 10 : 30);
    this.dir = join(WORK, "frames", slug);
  }
  static async start(browser: any, slug: string, o: ClipOptions): Promise<Clip> {
    const page = await open(browser, { ...o, clock: true });
    const clip = new Clip(page, slug, o);
    rmSync(clip.dir, { recursive: true, force: true });
    mkdirSync(clip.dir, { recursive: true });
    clip.cdp = await page.context().newCDPSession(page);
    await page.evaluate(POINTER.replace("__TOUCH__", String(!!o.phone)));
    clip.x = o.crop ? o.crop.x + o.crop.w * 0.62 : (o.w ?? 1440) * 0.62;
    clip.y = o.crop ? o.crop.y + o.crop.h * 0.66 : (o.h ?? 900) * 0.6;
    // A finger rests nowhere, so nothing starts hovered.
    if (!o.phone) await page.mouse.move(clip.x, clip.y);
    await page.evaluate(([x, y]: number[]) => (window as any).__pointer(x, y), [clip.x, clip.y]);
    await page.evaluate(filmAudio);
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 500));
    return clip;
  }
  /** One frame: time moves on by 1/fps, animations with it, then a screenshot. */
  private async frame() {
    const dt = 1000 / this.fps;
    await this.page.clock.runFor(dt);
    await this.page.evaluate((dt: number) => {
      const all = [document, ...[...document.querySelectorAll("iframe")].map((f) => { try { return (f as HTMLIFrameElement).contentDocument; } catch { return null; } })];
      for (const doc of all) {
        if (!doc) continue;
        for (const a of doc.getAnimations() as any[]) {
          if (a.__t === undefined) {
            a.pause();
            a.__t = 0;
          }
          a.__t += dt;
          // Past its end it finishes, so what waits on that (a card's copy that fades out) goes.
          try { if (a.__t >= a.effect.getComputedTiming().endTime) a.finish(); else a.currentTime = a.__t; } catch {}
        }
      }
      (window as any).__audio?.(dt / 1000);
    }, dt);
    const file = join(this.dir, `f${String(this.n++).padStart(5, "0")}.png`);
    await this.page.screenshot({ path: file, animations: "allow", caret: "initial", scale: "device", ...clipOf(this.o) });
    this.frames.push(file);
  }
  /** Lets time run, a frame at a time. */
  async run(seconds: number) {
    for (let i = 0; i < Math.round(seconds * this.fps); i++) await this.frame();
  }
  /** Runs until the page shows something (and real time passes for the mock), at most `max` seconds of film. */
  async until(check: () => Promise<boolean>, max = 4) {
    for (let i = 0; i < max * this.fps; i++) {
      if (await check()) return;
      await this.frame();
    }
    throw new Error(`${this.slug}: waited ${max}s of film for something that never showed`);
  }
  async untilVisible(selector: string | any, max = 4) {
    const locator = typeof selector === "string" ? this.page.locator(selector).first() : selector;
    await this.until(() => locator.isVisible(), max);
  }
  /** Runs until nothing of this kind shows any more: a toast, a spinner. */
  async untilGone(selector: string | any, max = 8) {
    const locator = typeof selector === "string" ? this.page.locator(selector) : selector;
    await this.until(async () => (await locator.count()) === 0 || !(await locator.first().isVisible()), max);
  }
  /** Rests on the newest frame without moving time. */
  hold(seconds: number) {
    const last = this.frames.at(-1);
    if (!last) throw new Error("hold needs a frame");
    for (let i = 0; i < Math.round(seconds * this.fps); i++) this.frames.push(last);
  }
  /** Shows or hides the pointer where it is. */
  async pointer(shown: boolean) {
    await this.page.evaluate(([x, y, s]: any[]) => (window as any).__pointer(x, y, s), [this.x, this.y, shown ? "show" : "hide"]);
  }
  /** Shows the pointer pressed or released where it is, without a click. */
  async pointerState(state: "down" | "up") {
    await this.page.evaluate(([x, y, s]: any[]) => (window as any).__pointer(x, y, s), [this.x, this.y, state]);
  }
  private async point(target: any): Promise<{ x: number; y: number }> {
    if (typeof target === "object" && "x" in target) return target;
    const locator = typeof target === "string" ? this.page.locator(target).first() : target;
    await locator.scrollIntoViewIfNeeded().catch(() => {});
    const box = await locator.boundingBox({ timeout: 3000 });
    if (!box) throw new Error(`${this.slug}: nothing to point at: ${target}`);
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  }
  /** Moves the pointer to a place or an element, eased, over `seconds`. */
  async moveTo(target: any, seconds = 0.6, at?: { dx?: number; dy?: number }) {
    const to = await this.point(target);
    to.x += at?.dx ?? 0;
    to.y += at?.dy ?? 0;
    const from = { x: this.x, y: this.y };
    const steps = Math.max(1, Math.round(seconds * this.fps));
    for (let i = 1; i <= steps; i++) {
      const t = ease(i / steps);
      this.x = from.x + (to.x - from.x) * t;
      this.y = from.y + (to.y - from.y) * t;
      await this.page.mouse.move(this.x, this.y);
      await this.page.evaluate(([x, y]: number[]) => (window as any).__pointer(x, y, "show"), [this.x, this.y]);
      await this.frame();
    }
  }
  /** Presses and releases where the pointer is, with frames between. */
  async press(downFrames = 3) {
    await this.page.evaluate(([x, y]: number[]) => (window as any).__pointer(x, y, "down"), [this.x, this.y]);
    await this.page.mouse.down();
    for (let i = 0; i < downFrames; i++) await this.frame();
    await this.page.mouse.up();
    await this.page.evaluate(([x, y]: number[]) => (window as any).__pointer(x, y, "up"), [this.x, this.y]);
    await this.frame();
  }
  /** Moves to an element and clicks it. */
  async click(target: any, seconds = 0.6, at?: { dx?: number; dy?: number }) {
    await this.moveTo(target, seconds, at);
    await this.run(0.12);
    await this.press();
  }
  /** Drags from where the pointer is to a place, eased. */
  async dragTo(target: any, seconds = 0.8, at?: { dx?: number; dy?: number }) {
    await this.page.evaluate(([x, y]: number[]) => (window as any).__pointer(x, y, "down"), [this.x, this.y]);
    await this.page.mouse.down();
    await this.run(0.1);
    await this.moveTo(target, seconds, at);
    await this.run(0.1);
    await this.page.mouse.up();
    await this.page.evaluate(([x, y]: number[]) => (window as any).__pointer(x, y, "up"), [this.x, this.y]);
    await this.frame();
  }
  /** Scrolls under the pointer by `dy` pixels over `seconds`, eased. */
  async scroll(dy: number, seconds = 0.8) {
    const steps = Math.max(1, Math.round(seconds * this.fps));
    let done = 0;
    for (let i = 1; i <= steps; i++) {
      const to = Math.round(dy * ease(i / steps));
      await this.page.mouse.wheel(0, to - done);
      done = to;
      await this.frame();
    }
  }
  /** Types into the focused field, a few frames a key. */
  async type(text: string, framesPerKey = 2) {
    for (const ch of text) {
      await this.page.keyboard.type(ch);
      for (let i = 0; i < framesPerKey; i++) await this.frame();
    }
  }
  async key(key: string, seconds = 0.2) {
    await this.page.keyboard.press(key);
    await this.run(seconds);
  }
  /** Notes what the page shows now, for the leak check. */
  async note() {
    await note(this.slug, this.page);
  }
  /** Where the film is now, in seconds: for `marks`. */
  get now() {
    return Math.round((this.frames.length / this.fps) * 100) / 100;
  }
  /** Encodes the frames to MP4 under the size limit and writes the poster and the manifest. `marks` names moments of the clip, in seconds, for the films. */
  async finish(meta: Meta, o: { poster?: number; maxBytes?: number; marks?: Record<string, number> } = {}) {
    await this.note();
    await this.page.context().close();
    const seconds = this.frames.length / this.fps;
    const poster = this.frames[Math.min(this.frames.length - 1, Math.round((o.poster ?? 0) * this.fps))];
    this.sheet(poster);
    if (DRAFT) return console.log("draft", this.slug, `${seconds.toFixed(1)}s`);
    mkdirSync(PUBLIC, { recursive: true });
    const list = join(this.dir, "frames.txt");
    writeFileSync(list, this.frames.map((f) => `file '${f}'\nduration ${1 / this.fps}`).join("\n") + "\n");
    const mp4 = join(PUBLIC, `${this.slug}.mp4`);
    const max = o.maxBytes ?? 2_400_000;
    for (const crf of [18, 21, 24, 27, 30, 33]) {
      execFileSync("nice", ["-n", "15", "ffmpeg", "-y", "-v", "error", "-f", "concat", "-safe", "0", "-i", list, "-vf", `fps=${this.fps},pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p`, "-c:v", "libx264", "-preset", "slow", "-crf", String(crf), "-tune", "animation", "-movflags", "+faststart", "-an", mp4]);
      if (statSync(mp4).size <= max) break;
    }
    execFileSync("ffmpeg", ["-y", "-v", "error", "-i", poster, "-q:v", "3", join(PUBLIC, `${this.slug}.jpg`)]);
    writeManifest(this.slug, { kind: "clip", surface: meta.surface, src: `/media/${this.slug}.mp4`, poster: `/media/${this.slug}.jpg`, ...size(mp4), seconds: Math.round(seconds * 10) / 10, alt: meta.alt, frame: meta.frame, ...(o.marks ? { marks: o.marks } : {}) });
    console.log("clip", this.slug, `${seconds.toFixed(1)}s`, `${(statSync(mp4).size / 1e6).toFixed(2)} MB`);
  }
  /** A contact sheet of eight frames, and a desktop clip's poster at the width the site shows it, to look at before publishing. */
  private sheet(poster: string) {
    const dir = join(DRAFT ?? WORK, "sheets");
    mkdirSync(dir, { recursive: true });
    const picks = Array.from({ length: 8 }, (_, i) => this.frames[Math.min(this.frames.length - 1, Math.round(((i + 0.5) * this.frames.length) / 8))]);
    const phone = !!this.o.phone;
    execFileSync("ffmpeg", ["-y", "-v", "error", ...picks.flatMap((f) => ["-i", f]), "-filter_complex", `${picks.map((_, i) => `[${i}:v]scale=${phone ? 480 : 960}:-1[s${i}]`).join(";")};${picks.map((_, i) => `[s${i}]`).join("")}xstack=inputs=8:layout=${phone ? "0_0|w0_0|w0+w1_0|w0+w1+w2_0|0_h0|w0_h0|w0+w1_h0|w0+w1+w2_h0" : "0_0|w0_0|0_h0|w0_h0|0_h0+h1|w0_h0+h1|0_h0+h1+h2|w0_h0+h1+h2"}`, "-frames:v", "1", join(dir, `${this.slug}.png`)]);
    if (!phone) execFileSync("ffmpeg", ["-y", "-v", "error", "-i", poster, "-vf", "scale=690:-1", join(dir, `${this.slug}-690.png`)]);
  }
}

// MARK: Leak check

const LEAKS = /gngeorgiev|georgi|bombay|arch\.|claude-1000|\/tmp\/|vendetta-wt|localhost|127\.0\.0\.1|mock-|acme|@[a-z0-9-]+\.(com|net|org|io)\b|ghp_|sk-[a-z0-9]{8}|xox[bp]-/i;
/** Fails when any text a published frame showed names something real or a test fixture. */
export function checkLeaks(slugs?: string[]) {
  const dir = join(WORK, "text");
  let bad = 0;
  for (const slug of slugs ?? Object.keys(seen)) {
    const file = join(dir, `${slug}.txt`);
    if (!existsSync(file)) continue;
    for (const line of readFileSync(file, "utf8").split("\n")) {
      if (LEAKS.test(line)) {
        bad++;
        console.error(`LEAK ${slug}: ${line.trim().slice(0, 160)}`);
      }
    }
  }
  if (bad) throw new Error(`${bad} leaked lines`);
}
