// Home Screen pins: `page home_pin` and `home_unpin`, the `home` list snapshots and events
// carry, and a pin's web app (`/pin.webmanifest`, `/pin-icon.svg`), as the app plugin
// makes them (plugins/app/src/app/home.rs, plugins/app/src/app_web.rs `pin_file`): change both together.

import type { J } from "./base";
import { emit } from "./engine";
import { instanceTopic } from "./apps";
import { blobs, messages, pageBlobId, pageStates, pageTitleOf, topics } from "./world";

/** The pinned pages by name, in the order pinned. */
const home: string[] = [];
/** The list the last `home` event showed, as JSON. */
let shown = "[]";

const MAX_HOME_PINS = 24;
const MAX_GLANCE_CHARS = 120;

export function resetHome() {
  home.length = 0;
  shown = "[]";
}

/** A page's `<meta name="NAME" content="…">`: a short id, else nothing. */
function pageMeta(html: string, name: string): string | undefined {
  const head = html.slice(0, 64 * 1024).split(/<\/head/i)[0];
  for (const tag of head.match(/<meta\b[^>]*>/gi) ?? []) {
    const attr = (key: string) => new RegExp(`\\s${key}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>/]+))`, "i").exec(tag)?.slice(1).find((v) => v !== undefined);
    if (attr("name")?.toLowerCase() !== name) continue;
    const value = attr("content")?.trim() ?? "";
    return value && value.length <= 64 && (value.match(/\//g) ?? []).length <= 1 && /^[a-z0-9\-_/.]+$/.test(value) ? value : undefined;
  }
  return undefined;
}

/** The `glance` of a page's saved state: one line, at most 120 characters. */
function glanceOf(page: string): string | undefined {
  const value = (pageStates[page] as J | null | undefined)?.glance;
  if (typeof value !== "string") return undefined;
  const line = value.split(/\s+/).filter(Boolean).join(" ");
  const chars = [...line].filter((ch) => !/\p{Cc}/u.test(ch));
  const text = chars.length > MAX_GLANCE_CHARS ? chars.slice(0, MAX_GLANCE_CHARS - 1).join("") + "…" : chars.join("");
  return text || undefined;
}

/** The chat a page was last delivered or pinned in; nothing for the root chat. */
function chatOf(page: string): string | undefined {
  const pinned = Object.values(topics).find((t: J) => t.pins?.some((p: J) => p.page === page));
  const carrier = messages.findLast((m) => m.blobs?.some((b: J) => blobs[b.id]?.file_name?.replace(/\.html?$/i, "") === page));
  const topic = carrier ? carrier.topic : (pinned?.id ?? instanceTopic(page));
  return topic && topics[topic] ? topic : undefined;
}

/** Every pin as its page now is; a page that is gone is left out. */
export function homePins(): J[] {
  return home.flatMap((page) => {
    const blob = pageBlobId(page);
    if (!blob) return [];
    const html = Buffer.from(blobs[blob].data, "base64").toString();
    const pin: J = { page, title: pageTitleOf(blob) ?? page, blob };
    const app = pageMeta(html, "vendetta-app");
    const icon = pageMeta(html, "vendetta-icon");
    const glance = glanceOf(page);
    const topic = chatOf(page);
    if (app) pin.app = app;
    if (icon) pin.icon = icon;
    if (glance) pin.glance = glance;
    if (topic) pin.topic = topic;
    return [pin];
  });
}

/** What a snapshot carries: `home` only when there are pins. */
export function homeField(): J {
  const pins = homePins();
  return pins.length ? { home: pins } : {};
}

function emitHome() {
  const pins = homePins();
  shown = JSON.stringify(pins);
  emit({ type: "home", pins });
}

/** Tells every device when a pin's page or glance changed since the last `home` event. */
export function watchHome() {
  if (JSON.stringify(homePins()) !== shown) emitHome();
}

/** `page home_pin {page}` and `home_unpin {page}`: the answer's fields; every device gets the `home` event. */
export function homeAction(action: string, page: unknown): J | undefined {
  if (action !== "home_pin" && action !== "home_unpin") return undefined;
  if (typeof page !== "string" || !page) return { ok: false, message: "That is not a page" };
  if (action === "home_pin" && !home.includes(page)) {
    if (!pageBlobId(page)) return { ok: false, message: "That page is no longer in the pages folder" };
    if (home.length >= MAX_HOME_PINS) return { ok: false, message: `The Home Screen holds at most ${MAX_HOME_PINS} pins; remove one first` };
    home.push(page);
  }
  if (action === "home_unpin") {
    const at = home.indexOf(page);
    if (at >= 0) home.splice(at, 1);
  }
  emitHome();
  return { ok: true };
}

/** Bytes as the server percent-encodes them: unreserved characters kept. */
function encode(text: string): string {
  return [...new TextEncoder().encode(text)].map((byte) => (/[A-Za-z0-9\-_.~]/.test(String.fromCharCode(byte)) ? String.fromCharCode(byte) : `%${byte.toString(16).toUpperCase().padStart(2, "0")}`)).join("");
}

/** `/pin.webmanifest?page=PAGE&title=TITLE` and `/pin-icon.svg?title=TITLE`, from the link alone. */
export function pinFile(url: URL): Response | undefined {
  if (url.pathname !== "/pin.webmanifest" && url.pathname !== "/pin-icon.svg") return undefined;
  const words = (url.searchParams.get("title") ?? "").split(/\s+/).filter(Boolean).join(" ");
  const title = [...words].filter((ch) => !/\p{Cc}/u.test(ch)).slice(0, 120).join("") || "Vendetta";
  const headers = { "Cache-Control": "no-cache" };
  if (url.pathname === "/pin.webmanifest") {
    const page = url.searchParams.get("page");
    if (!page || new TextEncoder().encode(page).length > 200 || page.startsWith(".") || /[/\p{Cc}]/u.test(page)) return new Response("Not found", { status: 404 });
    const start = `/?pin=${encode(page)}`;
    const manifest = {
      id: start,
      name: title,
      short_name: [...title].slice(0, 12).join(""),
      start_url: start,
      scope: "/",
      display: "standalone",
      background_color: "#141518",
      theme_color: "#141518",
      icons: [{ src: `/pin-icon.svg?title=${encode(title)}`, sizes: "any", type: "image/svg+xml", purpose: "any" }],
    };
    return new Response(JSON.stringify(manifest), { headers: { ...headers, "Content-Type": "application/manifest+json" } });
  }
  const first = [...title].find((ch) => /[\p{L}\p{N}]/u.test(ch));
  const letter = first ? first.toUpperCase() : "V";
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><rect width="512" height="512" fill="#141518"/>` +
    `<rect x="176" y="392" width="160" height="16" fill="#ff4d5e"/><text x="256" y="330" text-anchor="middle" fill="#edeef0" ` +
    `font-family="-apple-system, system-ui, sans-serif" font-size="260" font-weight="600">${letter}</text></svg>`;
  return new Response(svg, { headers: { ...headers, "Content-Type": "image/svg+xml" } });
}
