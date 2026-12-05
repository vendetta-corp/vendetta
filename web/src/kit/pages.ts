// Agents' interactive pages: which page a blob is, a chat's pins, what a page
// sent and the agent's answer, and the document a page runs in.
import { type Message, type Pin, isBlank } from "./models";
import * as kit from "./rust";
import type { HomePin } from "./wire";

export type { HomePin };

/** A page's saved state is at most this many bytes of JSON. */
export const PAGE_STATE_LIMIT = 256 * 1024;

/** How long after the owner's tap or key press a page may send. */
export const PAGE_SEND_WINDOW = 5_000;

/** A page's name, its file name without `.html`, which its pin keeps as the agent rewrites it. */
export function pageName(blob: { fileName?: string }): string | undefined {
  return blob.fileName?.replace(/\.html?$/i, "") || undefined;
}

/** The page's `<title>`, or else its file name made readable. */
export function pageTitle(html: string, fileName = "Page"): string {
  const match = /<title[^>]*>([^<]*)<\/title>/i.exec(html);
  const title = match?.[1]?.trim();
  if (title) return title;
  const words = fileName.replace(/\.html?$/i, "").replace(/^\d{4}-\d{2}-\d{2}-/, "").replace(/[-_]+/g, " ").trim();
  return words ? words[0].toUpperCase() + words.slice(1) : "Page";
}

/** This page's pin in a chat, by its name, or by its blob when it has none. */
export function pinOf(pins: Pin[] | undefined, blob: { id: string; fileName?: string }): Pin | undefined {
  const name = pageName(blob);
  return pins?.find((pin) => (name ? pin.page === name : pin.blob === blob.id));
}

/** The page a `?page=<name>` address names, as agents link pages for the desktop. */
export function linkedPageName(search: string): string | undefined {
  const name = new URLSearchParams(search).get("page")?.trim();
  return name || undefined;
}

/** The address without its `?page=` parameter, once the page it named is open. */
export function withoutPageLink(href: string): string {
  const url = new URL(href);
  url.searchParams.delete("page");
  return url.pathname + url.search + url.hash;
}

/**
 * The page a link in a message names: a `file://` link's file without
 * `.html`, or a web link's `?page=` parameter.
 */
export function pageLinkTarget(href: string): { name: string; web: boolean; origin?: string } | undefined {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return undefined;
  }
  if (url.protocol === "file:") {
    const file = decodeURIComponent(url.pathname.split("/").pop() ?? "");
    return /\.html?$/i.test(file) ? { name: file.replace(/\.html?$/i, ""), web: false } : undefined;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return undefined;
  const name = linkedPageName(url.search);
  return name ? { name, web: true, origin: url.origin } : undefined;
}

/** What `open` answers for a page by name: its current blob, title, and chat, if it has one. */
export interface OpenedPage {
  name: string;
  blob: string;
  title: string;
  /** The chat it was sent in; `null` when none, so it cannot send. */
  topic: string | null;
}

export function parseOpened(name: string, value: unknown): OpenedPage | undefined {
  const fields = value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  if (typeof fields.blob !== "string" || !fields.blob) return undefined;
  const title = typeof fields.title === "string" && fields.title.trim() ? fields.title.trim() : pageTitle("", `${name}.html`);
  return { name, blob: fields.blob, title, topic: typeof fields.topic === "string" && fields.topic ? fields.topic : null };
}

/** Pins newest first, as the strip lists them. */
export function newestFirst(pins: Pin[]): Pin[] {
  return pins.slice().reverse();
}

/** What the agent made of a message sent from a page, as iOS's `PageReply`. */
export type PageReply =
  /** Nothing yet. */
  | { kind: "waiting" }
  /** The turn is running; its newest line, when it has said more than thinking. */
  | { kind: "working"; line?: string }
  /** A question waiting for the owner. */
  | { kind: "question"; message: Message }
  /** The final reply, or a notice such as a refusal. */
  | { kind: "reply"; message: Message };

/** What a page sent and the agent's answer so far, from the chat's messages. */
export interface Exchange {
  /** The message as the chat holds it: sending, then delivered. */
  sent?: Message;
  reply: PageReply;
}

/** A question menu that takes no more answers. */
const resolvedQuestion = (m: Message): boolean => m.format === "question" && !!m.question && (m.question.resolved === true || m.buttons.length === 0);

/**
 * The exchange a page started with the message sent under `clientId`: every
 * agent message after it, oldest first, without transcript copies, read by the
 * shared kit; alerts, timers, blank messages, and questions that take no more
 * answers are not the answer.
 */
export function exchange(list: Message[], clientId: string): Exchange {
  const index = list.findLastIndex((m) => m.from === "owner" && m.clientId === clientId);
  if (index < 0) return { reply: { kind: "waiting" } };
  const replies = list.slice(index + 1).filter((m) => m.from === "agent" && !m.history);
  const facts = replies.map((m) => ({ skip: !!m.alert || !!m.timer || isBlank(m) || resolvedQuestion(m), format: m.format, responses: m.responses ?? [], thinking: m.thinking ?? [] }));
  const read = JSON.parse(kit.pageReply(JSON.stringify(facts))) as { kind: PageReply["kind"]; index: number | null; line: string | null };
  const reply: PageReply =
    read.kind === "working" ? { kind: "working", ...(read.line !== null ? { line: read.line } : {}) } : (read.kind === "question" || read.kind === "reply") && read.index !== null ? { kind: read.kind, message: replies[read.index] } : { kind: "waiting" };
  return { sent: list[index], reply };
}

/** What the panel says while the agent has said nothing: how the send went. */
export function waitingText(sent: Message | undefined): string {
  return kit.pageWaitingText(sent?.delivery, sent?.reason);
}


/** Whether a page's value fits as saved state: JSON, and small enough. */
export function stateProblem(value: unknown): string | undefined {
  let text: string | undefined;
  try {
    text = JSON.stringify(value);
  } catch {
    return "The page's state must be plain JSON";
  }
  if (text === undefined) return "The page's state must be plain JSON";
  if (new TextEncoder().encode(text).length > PAGE_STATE_LIMIT) return "The page's state is larger than 256 KiB";
  return undefined;
}

const PAGE_POLICY = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:";

/**
 * The script every page runs first. It offers `vendetta.send(text)` and
 * `vendetta.state` (`load`, `save`, and `onchange`, which the host calls with
 * each new saved value it hears of), and keeps the `webkit.messageHandlers.vendetta` handler
 * the skill used. Requests travel on a private channel the page's own code
 * never sees: the script removes itself before the page runs, so the token
 * that opened the channel is gone too. A send counts only within five
 * seconds of the owner's own click or key press on the page. It reports the
 * page's height once the frame has a width: a frame not yet laid out is 0 px
 * wide, and the page would measure every word on a line of its own.
 */
export function pageScript(token: string): string {
  return `(function(){
var token=${JSON.stringify(token)},window_=${PAGE_SEND_WINDOW},channel=new MessageChannel(),port=channel.port1,seq=0,waiting={},touched=0;
var me=document.currentScript;if(me&&me.parentNode)me.parentNode.removeChild(me);
parent.postMessage({vendettaPage:token,kind:"hello"},"*",[channel.port2]);
function note(e){if(e.isTrusted)touched=Date.now()}
addEventListener("click",note,true);addEventListener("keydown",note,true);
var listeners=[];
port.onmessage=function(e){var d=e.data||{};if(d.method==="state"){listeners.slice().forEach(function(f){try{f(d.value===undefined?null:d.value)}catch(err){console.error(err)}});return}var w=waiting[d.id];if(!w)return;delete waiting[d.id];if(d.ok)w.resolve(d.value===undefined?null:d.value);else w.reject(new Error(d.message||"Vendetta refused it"))};
function call(method,fields){return new Promise(function(resolve,reject){var id=String(++seq);waiting[id]={resolve:resolve,reject:reject};var m={id:id,method:method};for(var k in fields)m[k]=fields[k];port.postMessage(m)})}
function send(text){
if(typeof text!=="string"||!text.trim())return Promise.reject(new Error("vendetta.send needs text"));
if(!touched||Date.now()-touched>window_)return Promise.reject(new Error("vendetta.send works only within 5 seconds of a tap or key press on the page"));
return call("send",{text:text});
}
function save(value){var json;try{json=JSON.stringify(value)}catch(e){return Promise.reject(new Error("vendetta.state.save takes plain JSON"))}if(json===undefined)return Promise.reject(new Error("vendetta.state.save takes plain JSON"));return call("save",{json:json})}
function load(){return call("load",{})}
function onchange(f){if(typeof f!=="function")throw new TypeError("vendetta.state.onchange takes a function");listeners.push(f);return function(){var i=listeners.indexOf(f);if(i>=0)listeners.splice(i,1)}}
var api={send:send,state:Object.freeze({load:load,save:save,onchange:onchange})};
window.vendetta=Object.freeze(api);
var handler={postMessage:function(m){if(m&&typeof m.reply==="string")send(m.reply).catch(function(e){console.warn(e.message)})}};
window.webkit=window.webkit||{};window.webkit.messageHandlers=window.webkit.messageHandlers||{};
window.webkit.messageHandlers.vendetta=handler;
function size(){if(!innerWidth)return;port.postMessage({method:"height",height:Math.ceil(document.documentElement.getBoundingClientRect().height)})}
document.addEventListener("click",function(e){var a=e.target&&e.target.closest&&e.target.closest("a[href]");if(!a)return;var h=a.getAttribute("href");if(/^(https?|mailto|tel):/i.test(h)){a.target="_blank";a.rel="noopener noreferrer";return}e.preventDefault();if(h.charAt(0)==="#"){var t=h.length>1&&document.getElementById(decodeURIComponent(h.slice(1)));if(t)t.scrollIntoView()}},true);
document.addEventListener("submit",function(e){e.preventDefault()},true);
addEventListener("load",function(){size();new ResizeObserver(size).observe(document.documentElement)});
})();`;
}

/**
 * A page as it runs: sandboxed with no network, an opaque origin, inline code
 * only, and the script above ahead of anything the page has.
 */
export function pageDocument(html: string, token: string): string {
  const head = `<meta http-equiv="Content-Security-Policy" content="${PAGE_POLICY}"><script>${pageScript(token)}</script>`;
  // `<head>`, never `<header>`.
  if (/<head(\s[^>]*)?>/i.test(html)) return html.replace(/<head(\s[^>]*)?>/i, (m) => m + head);
  if (/<html(\s[^>]*)?>/i.test(html)) return html.replace(/<html(\s[^>]*)?>/i, (m) => `${m}<head>${head}</head>`);
  return `<!doctype html><html><head>${head}</head><body>${html}</body></html>`;
}

// MARK: Home Screen pins

/** The Home Screen pins a snapshot's `home` or a `home` event's `pins` lists; anything unreadable is left out. */
export function parseHomePins(value: unknown): HomePin[] {
  if (!Array.isArray(value)) return [];
  const text = (v: unknown) => (typeof v === "string" && v ? v : undefined);
  return value.flatMap((item): HomePin[] => {
    const fields = item && typeof item === "object" ? (item as Record<string, unknown>) : {};
    const page = text(fields.page);
    const blob = text(fields.blob);
    if (!page || !blob) return [];
    const pin: HomePin = { page, blob, title: text(fields.title)?.trim() || pageTitle("", `${page}.html`) };
    for (const key of ["app", "icon", "glance", "topic"] as const) {
      const v = text(fields[key]);
      if (v) pin[key] = v;
    }
    return [pin];
  });
}

/** The pin a `?pin=<name>` address opens full screen, as an installed pin starts. */
export function linkedPinName(search: string): string | undefined {
  const name = new URLSearchParams(search).get("pin")?.trim();
  return name || undefined;
}

/** A pin's own address: its page full screen, the start of its web app. */
export function pinHref(page: string): string {
  return `/?pin=${encodeURIComponent(page)}`;
}

/** A pin's web app manifest, which the server makes from the link alone. */
export function pinManifestHref(page: string, title: string): string {
  return `/pin.webmanifest?page=${encodeURIComponent(page)}&title=${encodeURIComponent(title)}`;
}

/** A pin's icon as the server draws it: the title's first letter on Vendetta's tile. */
export function pinIconHref(title: string): string {
  return `/pin-icon.svg?title=${encodeURIComponent(title)}`;
}

/** The letter a pin's icon shows, as the server picks it: the title's first letter or digit, else V. */
export function pinLetter(title: string): string {
  const first = [...title].find((ch) => /[\p{L}\p{N}]/u.test(ch));
  return first ? first.toUpperCase() : "V";
}

/** One tag the document carries while a pin is open: `<link>` or `<meta>`, with its attributes. */
export interface HeadTag {
  tag: "link" | "meta";
  attrs: Record<string, string>;
}

/**
 * What the document carries while a pin is open, so a browser installs it as its own
 * web app: its manifest, the Home Screen metas, and `touchIcon` (a PNG: iOS ignores
 * an SVG touch icon) when one could be drawn.
 */
export function pinHeadTags(page: string, title: string, touchIcon?: string): HeadTag[] {
  return [
    { tag: "link", attrs: { rel: "manifest", href: pinManifestHref(page, title) } },
    { tag: "meta", attrs: { name: "apple-mobile-web-app-capable", content: "yes" } },
    { tag: "meta", attrs: { name: "mobile-web-app-capable", content: "yes" } },
    { tag: "meta", attrs: { name: "apple-mobile-web-app-title", content: title } },
    { tag: "meta", attrs: { name: "apple-mobile-web-app-status-bar-style", content: "black-translucent" } },
    ...(touchIcon ? [{ tag: "link" as const, attrs: { rel: "apple-touch-icon", href: touchIcon } }] : []),
  ];
}
